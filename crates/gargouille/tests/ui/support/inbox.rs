//! What the inbox shows: its groups and rows.

use std::sync::Arc;

use gargouille::Workspace;
use gargouille_model::{ItemKey, Reason};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

use super::{Fake, SOURCES, TempDir, child_of, entry, key, open_workspace, setup, wait_until, write_agents};

pub fn row_id(number: u64) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("row-{}", key(number)).into())
}

/// The id of the inbox's group `name` (`needs-me`, `later`, `done`).
pub fn group(name: &str) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("inbox-group-{name}").into())
}

/// An inbox group as drawn: its title, whether it is open, its count, and the items drawn under it.
pub type DrawnGroup = (String, bool, String, Vec<u64>);

/// The inbox's groups `names` (as [`groups_named`]) in the first frame `check` holds of them (5 s
/// at most).
#[track_caller]
pub fn groups_when(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    names: &[&str],
    check: impl Fn(&[DrawnGroup]) -> bool,
) -> Vec<DrawnGroup> {
    let mut held = Vec::new();
    wait_until(cx, window, |window, _| {
        held = groups_in(window, names);
        check(&held)
    });
    held
}

/// The inbox's groups as drawn: each one's title, whether it is open, its count, and the items
/// drawn under it.
pub fn groups(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<DrawnGroup> {
    groups_named(cx, window, &["needs-me", "later", "done"])
}

/// [`groups`], those named `names`.
pub fn groups_named(cx: &mut TestAppContext, window: AnyWindowHandle, names: &[&str]) -> Vec<DrawnGroup> {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        groups_in(window, names)
    })
    .unwrap()
}

/// The inbox's groups `names` in the frame `window` last drew.
pub fn groups_in(window: &Window, names: &[&str]) -> Vec<DrawnGroup> {
    names
        .iter()
        .copied()
        .map(|name| {
            let header = window.find(child_of(&format!("inbox-group-{name}"), "header"));
            let count_id = child_of(&format!("inbox-group-{name}"), "count");
            let count = gpui_kit::base::test_support::texts(window)
                .into_iter()
                .find(|text| text.path().contains(&count_id))
                .map_or_else(String::new, |text| text.text().to_owned());
            let rows = window
                .find_all_by_role(Role::ListBoxOption)
                .into_iter()
                .filter(|row| row.path().contains(&group(name)))
                .filter_map(|row| {
                    let id = row.path().last()?.to_string();
                    (0..100).find(|&number| id.ends_with(&format!("row-{}", key(number))))
                })
                .collect();
            (
                header.label().unwrap_or_default().to_owned(),
                header.expanded() == Some(true),
                count,
                rows,
            )
        })
        .collect()
}

/// Opens or closes the inbox's group `name` with a click on its title.
pub fn toggle_group(cx: &mut TestAppContext, window: AnyWindowHandle, name: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(child_of(&format!("inbox-group-{name}"), "header"), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// The rows the inbox draws, every group open.
pub fn inbox_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<u64> {
    groups(cx, window)
        .into_iter()
        .flat_map(|(_, _, _, rows)| rows)
        .collect()
}

/// The numbers of the inbox's rows chosen together, in the list's order.
pub fn chosen_in_inbox(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>) -> Vec<u64> {
    cx.run_until_parked();
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        numbers(&shell.inbox().read(cx).chosen())
    })
}

pub fn numbers(keys: &[ItemKey]) -> Vec<u64> {
    keys.iter()
        .map(|key| match key.item() {
            gargouille_model::ItemRef::Change(number) | gargouille_model::ItemRef::Issue(number) => *number,
            other @ (gargouille_model::ItemRef::Ticket(_) | gargouille_model::ItemRef::Stack(_)) => {
                panic!("not a number: {other:?}")
            }
        })
        .collect()
}

/// An inbox of three reviews asked (1 to 3, the newest first), once drawn.
pub fn inbox_of_three(cx: &mut TestAppContext) -> (TempDir, AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=3).map(|n| entry(n, Reason::ReviewRequested)).collect();
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        (1..=3).all(|n| window.try_find(row_id(n)).is_some())
    });
    (dir, window, workspace)
}
