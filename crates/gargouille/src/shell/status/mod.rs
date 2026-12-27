//! What the status bar says: whether the sources are being read (and how far a long read is), when
//! they last were, what went wrong, how far the briefs being written are (and how many failed, to
//! retry), and what is left of each quota.

use std::time::Duration;

use gargouille_engine::{BriefsStatus, Status};
use gargouille_model::{Care, ItemKey, Timestamp};
use gargouille_ui::tokens::{ControlSize, Typography, TypographyExt as _};
use gargouille_ui::{Button, ButtonVariant, Label, StatusBar};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, ElementId, Entity, Hsla, SharedString, Subscription, Task, div};

use crate::state::{Bridge, SyncStatus};
use crate::text;

/// How often "read 3 min ago" is brought up to date.
const TICK: Duration = Duration::from_secs(30);
/// A quota below this share is shown as a warning.
const LOW_QUOTA: f64 = 0.25;

/// What the status bar at the bottom of the main window says.
pub struct StatusBarView {
    bridge: Entity<Bridge>,
    status: Entity<SyncStatus>,
    _status: Subscription,
    _inbox: Subscription,
    _tick: Task<()>,
}

impl std::fmt::Debug for StatusBarView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusBarView").finish_non_exhaustive()
    }
}

impl StatusBarView {
    /// The status bar of `bridge`'s engine.
    pub fn new(bridge: Entity<Bridge>, cx: &mut Context<Self>) -> Self {
        let status = bridge.read(cx).status().clone();
        let observe = cx.observe(&status, |_, _, cx| cx.notify());
        // The failed briefs counted are those of items that still need the user.
        let inbox = bridge.read(cx).inbox().clone();
        let inbox = cx.observe(&inbox, |_, _, cx| cx.notify());
        let tick = cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            bridge,
            status,
            _status: observe,
            _inbox: inbox,
            _tick: tick,
        }
    }
}

impl StatusBarView {
    /// The frame's status bar, `id` named `label`: the sync state and what went wrong at the
    /// start, the quotas and "Read now" at the end. Built by the frame, which observes this view,
    /// so that the bar's own spacer is the only one.
    pub fn bar(&self, id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> StatusBar {
        let status = self.status.read(cx).get().clone();
        let theme = cx.theme();
        let (muted, warning, danger) = (theme.muted_foreground, theme.warning, theme.danger);
        let now = Timestamp::now();

        let mut end = Vec::new();
        for (id, connection) in &status.connections {
            let Some(quota) = connection.quota else { continue };
            #[allow(clippy::cast_precision_loss, reason = "a share, for a colour")]
            let low = quota.limit > 0 && (quota.remaining as f64) < LOW_QUOTA * quota.limit as f64;
            let line = rust_i18n::t!(
                "status.quota",
                connection = id,
                remaining = quota.remaining,
                limit = quota.limit
            );
            end.push(label_line(
                ElementId::Name(format!("status-quota-{id}").into()),
                line.into_owned().into(),
                if low { warning } else { muted },
            ));
        }
        let engine = std::sync::Arc::clone(self.bridge.read(cx).engine());
        let bar = StatusBar::new(id, label).start(label_line("status-sync", sync_line(&status, now), muted));
        let bar = match problem(&status, now) {
            Some(line) => bar.start(label_line("status-problem", line, danger)),
            None => bar,
        };
        // Failed briefs of items that still need the user: one done or moved since is not counted.
        let inbox = self.bridge.read(cx).inbox().read(cx);
        let needs_me = |key: &ItemKey| {
            inbox
                .rows()
                .iter()
                .any(|row| &row.key == key && row.care == Care::NeedsMe && !row.done)
        };
        let bar = match briefs_line(&status.briefs, needs_me) {
            Some((line, _)) if status.briefs.running() => bar.start(label_line("status-briefs", line, muted)),
            Some((line, false)) => bar.start(label_line("status-briefs", line, warning)),
            Some((line, true)) => {
                let engine = std::sync::Arc::clone(&engine);
                bar.start(label_line("status-briefs", line, warning)).start(
                    Button::new("status-briefs-retry", text("status.briefs.retry"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .tooltip(text("status.briefs.retry_tooltip"))
                        // What it writes shows through the bridge, as the round goes.
                        .on_click(move |_, _, _| drop(engine.retry_briefs())),
                )
            }
            None => bar,
        };
        end.into_iter().fold(bar, StatusBar::end).end(
            Button::new("status-read-now", text("status.read_now"))
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_, _, _| engine.sync_now()),
        )
    }
}

/// "Widen the window to show the list": the list asked for is left out of a window too narrow
/// for it beside a page and its margin.
pub(crate) fn list_hidden(cx: &App) -> impl IntoElement + use<> {
    label_line(
        "status-list-hidden",
        text("status.list_hidden"),
        cx.theme().muted_foreground,
    )
}

fn label_line(id: impl Into<ElementId>, line: SharedString, color: Hsla) -> impl IntoElement {
    div().child(Label::new(line).id(id).typography(Typography::Sm).text_color(color))
}

/// Whether the sources are being read, or when they last were.
fn sync_line(status: &Status, now: Timestamp) -> SharedString {
    if !status.ready {
        return text("status.connecting");
    }
    if status.feeds.is_empty() {
        return text("status.no_sources");
    }
    // A long read says how far it is: the first feed telling.
    if let Some((feed, (done, total))) = status
        .feeds
        .values()
        .filter(|feed| feed.syncing)
        .find_map(|feed| Some((feed, feed.progress?)))
    {
        return rust_i18n::t!("status.progress", feed = feed.name, done = done, total = total)
            .into_owned()
            .into();
    }
    if status.feeds.values().any(|feed| feed.syncing) {
        return text("status.reading");
    }
    match status.feeds.values().filter_map(|feed| feed.last_poll_at).max() {
        Some(at) => ago("status.read", at, now),
        None => text("status.reading"),
    }
}

/// What the status bar says of the briefs, and whether it offers Retry: how far the round running
/// is; else how many failed of the items that still need the user (`needs_me`), with Retry while
/// the day has calls left; else that it has none. Nothing otherwise.
fn briefs_line(briefs: &BriefsStatus, needs_me: impl Fn(&ItemKey) -> bool) -> Option<(SharedString, bool)> {
    if briefs.running() {
        let line = rust_i18n::t!("status.briefs.writing", done = briefs.written, total = briefs.total());
        return Some((line.into_owned().into(), false));
    }
    let failed = match briefs.failed.iter().filter(|key| needs_me(key)).count() {
        0 => None,
        1 => Some(text("status.briefs.failed.one")),
        count => Some(
            rust_i18n::t!("status.briefs.failed.other", count = count)
                .into_owned()
                .into(),
        ),
    };
    match (failed, briefs.budget_spent) {
        (Some(failed), false) => Some((failed, true)),
        (Some(failed), true) => Some((
            rust_i18n::t!("status.briefs.failed_spent", failed = failed)
                .into_owned()
                .into(),
            false,
        )),
        (None, true) => Some((text("status.briefs.spent"), false)),
        (None, false) => None,
    }
}

/// The first thing that went wrong, and how many others did.
fn problem(status: &Status, now: Timestamp) -> Option<SharedString> {
    let offline = status.connections.iter().filter_map(|(id, connection)| {
        let since = connection.offline_since?;
        Some(SharedString::from(format!(
            "{id}: {}",
            ago("status.offline", since, now)
        )))
    });
    let errors = status
        .connections
        .iter()
        .filter(|(_, connection)| connection.offline_since.is_none())
        .filter_map(|(id, connection)| Some(format!("{id}: {}", connection.error.as_deref()?).into()))
        .chain(
            status
                .feeds
                .iter()
                .filter_map(|(id, feed)| Some(format!("{id}: {}", feed.error.as_deref()?).into())),
        );
    let problems: Vec<SharedString> = offline.chain(errors).collect();
    let first = problems.first()?.clone();
    Some(match problems.len() {
        1 => first,
        count => rust_i18n::t!("status.problems", first = first, more = count - 1)
            .into_owned()
            .into(),
    })
}

/// `key` with how long ago `at` was: just now, minutes, hours.
pub(super) fn ago(key: &str, at: Timestamp, now: Timestamp) -> SharedString {
    let minutes = (now.0 - at.0).max(0) / 60_000;
    let (now_key, minutes_key, hours_key) = (format!("{key}.now"), format!("{key}.minutes"), format!("{key}.hours"));
    let line = match minutes {
        0 => rust_i18n::t!(&now_key).into_owned(),
        1..=59 => rust_i18n::t!(&minutes_key, minutes = minutes).into_owned(),
        _ => rust_i18n::t!(&hours_key, hours = minutes / 60).into_owned(),
    };
    line.into()
}

#[cfg(test)]
mod tests {
    use gargouille_engine::{ConnectionStatus, FeedStatus};

    use super::*;

    fn status(feed: FeedStatus, connection: ConnectionStatus) -> Status {
        Status {
            ready: true,
            connections: [("github".to_owned(), connection)].into(),
            feeds: [("inbox".to_owned(), feed)].into(),
            ..Status::default()
        }
    }

    #[test]
    fn the_sync_line_says_what_is_happening() {
        let now = Timestamp(10 * 60_000);
        let read = |minutes_ago: i64| FeedStatus {
            last_poll_at: Some(Timestamp(now.0 - minutes_ago * 60_000)),
            ..FeedStatus::default()
        };
        let line = |feed| sync_line(&status(feed, ConnectionStatus::default()), now).to_string();
        assert_eq!(line(read(0)), "Read just now");
        assert_eq!(line(read(3)), "Read 3 min ago");
        assert_eq!(
            line(FeedStatus {
                syncing: true,
                ..read(3)
            }),
            "Reading…"
        );
        assert_eq!(sync_line(&Status::default(), now), "Connecting…");
        assert_eq!(
            line(FeedStatus {
                name: "Notifications".into(),
                syncing: true,
                progress: Some((120, 800)),
                ..read(3)
            }),
            "Notifications: 120 of 800",
            "how far a long read is"
        );
    }

    #[test]
    fn the_briefs_line_says_how_far_they_are_then_what_failed() {
        let key = |number: u64| gargouille_model::ItemKey::change("fake", "example.com", "acme/widget", number);
        let all = |_: &gargouille_model::ItemKey| true;
        let writing = BriefsStatus {
            queued: (6..=34).map(key).collect(),
            writing: (2..=5).map(key).collect(),
            written: 12,
            ..BriefsStatus::default()
        };
        assert_eq!(
            briefs_line(&writing, all).unwrap(),
            ("Writing briefs · 12 of 45".into(), false),
            "written, being written and queued"
        );
        let failed = |count: u64| BriefsStatus {
            failed: (1..=count).map(key).collect(),
            ..BriefsStatus::default()
        };
        assert_eq!(briefs_line(&failed(1), all).unwrap(), ("1 brief failed".into(), true));
        assert_eq!(briefs_line(&failed(3), all).unwrap(), ("3 briefs failed".into(), true));
        assert_eq!(
            briefs_line(&failed(3), |key| key
                != &gargouille_model::ItemKey::change("fake", "example.com", "acme/widget", 2))
            .unwrap(),
            ("2 briefs failed".into(), true),
            "an item that no longer needs the user is not counted"
        );
        assert_eq!(briefs_line(&failed(3), |_| false), None);
        let spent = |count: u64| BriefsStatus {
            budget_spent: true,
            ..failed(count)
        };
        assert_eq!(
            briefs_line(&spent(0), all).unwrap(),
            ("No brief calls left today".into(), false),
            "no Retry: it could not call"
        );
        assert_eq!(
            briefs_line(&spent(2), all).unwrap(),
            ("2 briefs failed · no brief calls left today".into(), false)
        );
        assert_eq!(briefs_line(&BriefsStatus::default(), all), None, "nothing to say");
    }

    #[test]
    fn problems_name_the_first_and_count_the_others() {
        let now = Timestamp(10 * 60_000);
        let offline = ConnectionStatus {
            offline_since: Some(Timestamp(0)),
            error: Some("unreachable: VPN down".into()),
            ..ConnectionStatus::default()
        };
        let failing = FeedStatus {
            error: Some("unreachable: VPN down".into()),
            ..FeedStatus::default()
        };
        assert_eq!(
            problem(&status(failing, offline), now).unwrap(),
            "github: offline for 10 min (and 1 more)"
        );
        assert_eq!(
            problem(&status(FeedStatus::default(), ConnectionStatus::default()), now),
            None
        );
    }
}
