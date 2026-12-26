//! A session's changes: what its worktree changed between two of its points (where it started,
//! a snapshot, now), file by file with its counts and its patch. From where it started to now at
//! first. Each pair is read once by the session's shared model ([`SessionModel::diff`]); those to
//! now again once a snapshot is taken, or when the user asks.

use gargouille_model::agent::SnapshotPoint;
use gargouille_ui::{
    Alert, AlertVariant, Button, ButtonVariant, DiffStat, DropdownMenu, Empty, IconName, Label, Menu, MenuItem,
    tokens::{ControlSize, Space},
};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, Role, SharedString, Subscription, TestSupportExt as _, Window, div};

use crate::state::{DiffRead, FileChange, SessionModel};
use crate::text;

/// The most files drawn; the others are counted.
const FILES_SHOWN: usize = 200;

/// Up to this many files, each shows its patch at first.
const FILES_OPEN: usize = 5;

/// The changes of one session working in a worktree.
pub struct SessionChanges {
    model: Entity<SessionModel>,
    from: SnapshotPoint,
    to: SnapshotPoint,
    /// What it shows; `None` while hidden (nothing is read then).
    shown: Option<DiffRead>,
    /// How much what it shows changes, in words: said once per diff read.
    said: Option<SharedString>,
    _model: Subscription,
}

impl std::fmt::Debug for SessionChanges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionChanges")
            .field("from", &self.from)
            .field("to", &self.to)
            .finish_non_exhaustive()
    }
}

/// Where `point` is among a session's points: where it started first, now last.
fn order(point: SnapshotPoint) -> u64 {
    match point {
        SnapshotPoint::Base => 0,
        SnapshotPoint::Snapshot(number) => number,
        SnapshotPoint::Now => u64::MAX,
    }
}

impl SessionChanges {
    /// The changes of `model`'s session, from where it started to now.
    pub fn new(model: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&model, |changes, _, cx| {
            if changes.shown.is_some() {
                changes.ask(cx);
            }
        });
        Self {
            model,
            from: SnapshotPoint::Base,
            to: SnapshotPoint::Now,
            shown: None,
            said: None,
            _model: observe,
        }
    }

    /// It is shown: what it shows is read, when it was not.
    pub fn show(&mut self, cx: &mut Context<Self>) {
        self.shown.get_or_insert(DiffRead::Reading);
        self.ask(cx);
    }

    /// It is hidden: nothing is read until it shows again (and nothing said of what it showed).
    pub fn hide(&mut self) {
        self.shown = None;
        self.said = None;
    }

    /// Shows the changes from `from` to `to`.
    pub fn choose(&mut self, from: SnapshotPoint, to: SnapshotPoint, cx: &mut Context<Self>) {
        self.from = from;
        self.to = to;
        self.ask(cx);
        cx.notify();
    }

    /// The diffs to now are read again, and those that could not be read.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, SessionModel::refresh_now);
    }

    /// Asks the model for the pair shown (kept to points the session has: a snapshot it no
    /// longer has is where it started; an end before the start is now).
    fn ask(&mut self, cx: &mut Context<Self>) {
        let numbers: Vec<u64> = self
            .model
            .read(cx)
            .snapshots()
            .iter()
            .map(|snapshot| snapshot.number)
            .collect();
        let has = |point: SnapshotPoint| match point {
            SnapshotPoint::Snapshot(number) => numbers.contains(&number),
            SnapshotPoint::Base | SnapshotPoint::Now => true,
        };
        if !has(self.from) || self.from == SnapshotPoint::Now {
            self.from = SnapshotPoint::Base;
        }
        if !has(self.to) || order(self.to) <= order(self.from) {
            self.to = SnapshotPoint::Now;
        }
        let (from, to) = (self.from, self.to);
        let read = self.model.update(cx, |model, cx| model.diff(from, to, cx));
        if self.shown.as_ref() != Some(&read) {
            self.said = match &read {
                DiffRead::Read(files) if !files.is_empty() => Some(summary(files).into()),
                _ => None,
            };
            self.shown = Some(read);
            cx.notify();
        }
    }

    /// The points a diff may start at (`to` false: not now), or end at (`to`: after its start).
    fn points(&self, to: bool, cx: &Context<Self>) -> Vec<SnapshotPoint> {
        let snapshots = self.model.read(cx).snapshots();
        let mut points = Vec::with_capacity(snapshots.len() + 2);
        points.push(SnapshotPoint::Base);
        points.extend(
            snapshots
                .iter()
                .map(|snapshot| SnapshotPoint::Snapshot(snapshot.number)),
        );
        points.push(SnapshotPoint::Now);
        if to {
            points.retain(|point| order(*point) > order(self.from));
        } else {
            points.retain(|point| *point != SnapshotPoint::Now);
        }
        points
    }

    fn picker(&self, to: bool, cx: &mut Context<Self>) -> DropdownMenu {
        let (id, chosen) = if to {
            ("session-changes-to", self.to)
        } else {
            ("session-changes-from", self.from)
        };
        let label: SharedString = match (to, chosen) {
            (false, SnapshotPoint::Snapshot(number)) => rust_i18n::t!("session.changes.from_snapshot", number = number)
                .into_owned()
                .into(),
            (true, SnapshotPoint::Snapshot(number)) => rust_i18n::t!("session.changes.to_snapshot", number = number)
                .into_owned()
                .into(),
            (_, SnapshotPoint::Base) => text("session.changes.from_base"),
            (_, SnapshotPoint::Now) => text("session.changes.to_now"),
        };
        let points = self.points(to, cx);
        let view = cx.entity().downgrade();
        DropdownMenu::new(
            Button::new(id, label)
                .variant(ButtonVariant::Outline)
                .size(ControlSize::Sm),
            move |_, _| {
                points.iter().fold(Menu::new(), |menu, &point| {
                    let view = view.clone();
                    menu.item(
                        MenuItem::new(point_said(point))
                            .checked(point == chosen)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    let (from, to) = if to { (view.from, point) } else { (point, view.to) };
                                    view.choose(from, to, cx);
                                });
                            }),
                    )
                })
            },
        )
    }

    /// The rows of `files`, each folded or open as its own: the row of a file is keyed by the
    /// session, the pair shown and the file, so a fold never carries over to another one.
    fn render_files(&self, files: &[FileChange], cx: &Context<Self>) -> gpui_kit::Div {
        let open = files.len() <= FILES_OPEN;
        let session = self.model.read(cx).key();
        let (from, to) = (self.from, self.to);
        let rows = files.iter().take(FILES_SHOWN).enumerate().map(|(index, file)| {
            div()
                .id(ElementId::Name(
                    format!("session-changes-{}-{from:?}-{to:?}-{}", session.0, file.path).into(),
                ))
                .child(
                    DiffStat::counted(
                        ElementId::Name(format!("session-changes-file-{index}").into()),
                        file.path.clone(),
                        file.added,
                        file.removed,
                    )
                    .patch(file.patch.clone())
                    .default_open(open),
                )
        });
        let more = files.len().saturating_sub(FILES_SHOWN);
        div()
            .flex()
            .flex_col()
            .gap(Space::Xs)
            .children(rows)
            .when(more > 0, |list| {
                list.child(
                    Label::secondary(rust_i18n::t!("session.changes.more", count = more).into_owned())
                        .id("session-changes-more"),
                )
            })
    }
}

/// What a point is called in a list of them.
fn point_said(point: SnapshotPoint) -> SharedString {
    match point {
        SnapshotPoint::Base => text("session.changes.base"),
        SnapshotPoint::Snapshot(number) => rust_i18n::t!("session.changes.snapshot", number = number)
            .into_owned()
            .into(),
        SnapshotPoint::Now => text("session.changes.now"),
    }
}

/// How much `files` change, in words.
fn summary(files: &[FileChange]) -> String {
    let (added, removed) = files.iter().fold((0, 0), |(added, removed), file| {
        (added + file.added, removed + file.removed)
    });
    let key = if files.len() == 1 {
        "session.changes.summary_one"
    } else {
        "session.changes.summary"
    };
    rust_i18n::t!(key, files = files.len(), added = added, removed = removed).into_owned()
}

impl Render for SessionChanges {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown.clone().unwrap_or(DiffRead::Reading);
        let said = self.said.clone();
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(Space::Sm)
            .child(self.picker(false, cx))
            .child(self.picker(true, cx))
            .child(
                Button::icon(
                    "session-changes-refresh",
                    IconName::RefreshCw,
                    text("session.changes.refresh"),
                )
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(cx.listener(|changes, _, _, cx| changes.refresh(cx))),
            )
            .children(said.map(|said| Label::secondary(said).id("session-changes-summary")));
        let body = match shown {
            DiffRead::Reading => Label::secondary(text("session.changes.reading"))
                .id("session-changes-reading")
                .into_any_element(),
            DiffRead::Failed(why) => div()
                .id("session-changes-failed")
                .test_support()
                .role(Role::Alert)
                .aria_label(why.clone())
                .child(Alert::new("session-changes-alert", AlertVariant::Destructive, why))
                .into_any_element(),
            DiffRead::TooLarge => Empty::new(
                "session-changes-too-large",
                IconName::FileDiff,
                text("session.changes.too_large"),
            )
            .description(text("session.changes.too_large.description"))
            .into_any_element(),
            DiffRead::Read(files) if files.is_empty() => {
                Empty::new("session-changes-none", IconName::FileDiff, text("session.changes.none"))
                    .description(text("session.changes.none.description"))
                    .into_any_element()
            }
            DiffRead::Read(files) => self.render_files(&files, cx).into_any_element(),
        };
        div()
            .id("session-changes")
            .test_support()
            .role(Role::Region)
            .aria_label(text("session.changes"))
            .size_full()
            .flex()
            .flex_col()
            .gap(Space::Md)
            .px(Space::Xl)
            .py(Space::Md)
            .child(header)
            .child(
                div()
                    .id("session-changes-files")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_are_ordered_from_where_it_started_to_now() {
        assert!(order(SnapshotPoint::Base) < order(SnapshotPoint::Snapshot(1)));
        assert!(order(SnapshotPoint::Snapshot(1)) < order(SnapshotPoint::Snapshot(2)));
        assert!(order(SnapshotPoint::Snapshot(u64::MAX - 1)) < order(SnapshotPoint::Now));
    }
}
