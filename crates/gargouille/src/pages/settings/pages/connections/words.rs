//! What a connection's tokens may do and what its feeds read, in words.

use gargouille_engine::ConnectionCheck;
use gargouille_model::Timestamp;
use gargouille_source::{Account, FeedConfig, Scopes};
use gpui_kit::SharedString;

use crate::text;

/// What a token may do, at the end of its row: "Can write", "Read only", or that a fine-grained
/// token does not list its scopes; nothing when the source does not say.
pub(super) fn access(account: &Account) -> Option<SharedString> {
    match (account.can_write(), &account.scopes) {
        (Some(true), _) => Some(text("settings.access.write")),
        (Some(false), _) => Some(text("settings.access.read")),
        (None, Scopes::FineGrained) => Some(text("settings.access.fine_grained")),
        (None, _) => None,
    }
}

/// What a connection may do, with the token it acts with: its write token when one is stored
/// (one that failed cannot act), else its read token.
pub(super) fn connection_access(check: &ConnectionCheck) -> Option<SharedString> {
    match &check.write {
        Some(Ok(write)) => access(write),
        Some(Err(_)) => Some(text("settings.access.read")),
        None => access(&check.read),
    }
}

/// The scopes a token lacks, said in its row: "missing repo"; nothing when it lacks none.
pub(super) fn missing(scopes: &[String]) -> Option<String> {
    (!scopes.is_empty()).then(|| rust_i18n::t!("settings.scopes.missing", scopes = scopes.join(", ")).into_owned())
}

/// How long ago `at` was, said of a test: "tested just now", "tested 3 min ago".
pub(super) fn tested(at: Timestamp, now: Timestamp) -> SharedString {
    let minutes = (now.0 - at.0).max(0) / 60_000;
    let line = match minutes {
        0 => rust_i18n::t!("settings.tested.now").into_owned(),
        1..=59 => rust_i18n::t!("settings.tested.minutes", minutes = minutes).into_owned(),
        _ => rust_i18n::t!("settings.tested.hours", hours = minutes / 60).into_owned(),
    };
    line.into()
}

/// What a feed reads, in a few words: "Notifications of the last 14 days", "Project board
/// acme/3, by Status", "Issues matching is:open assignee:@me"; its kind's label (`label`) when its options say nothing more.
pub(crate) fn feed_about(feed: &FeedConfig, label: &str) -> SharedString {
    let option = |name: &str| {
        feed.options
            .get(name)
            .map(|value| value.as_str().map_or_else(|| value.to_string(), str::to_owned))
    };
    let line = if let Some(days) = option("days") {
        rust_i18n::t!("settings.feed.about.days", kind = label, days = days)
    } else if let (Some(owner), Some(number)) = (option("owner"), option("number")) {
        if let Some(status) = option("status_field") {
            rust_i18n::t!(
                "settings.feed.about.project_by",
                owner = owner,
                number = number,
                status = status
            )
        } else {
            rust_i18n::t!("settings.feed.about.project", owner = owner, number = number)
        }
    } else if let Some(query) = option("query") {
        rust_i18n::t!("settings.feed.about.query", query = query)
    } else if let Some(search) = option("search") {
        rust_i18n::t!("settings.feed.about.query", query = search)
    } else if let Some(filter) = option("filter") {
        rust_i18n::t!("settings.feed.about.filter", filter = filter)
    } else if let Some(board) = option("board") {
        rust_i18n::t!("settings.feed.about.board", board = board)
    } else {
        return label.to_owned().into();
    };
    line.into_owned().into()
}

/// A feed's name: the one the user gave it, or its id.
pub(super) fn feed_name(feed: &FeedConfig) -> String {
    feed.name.clone().unwrap_or_else(|| feed.id.clone())
}

#[cfg(test)]
mod tests {
    use gargouille_source::FeedConfig;

    use super::*;

    /// A feed with `options`, as `sources.toml` writes them.
    fn feed(options: &str) -> FeedConfig {
        toml::from_str(&format!("id = \"f\"\nconnection = \"c\"\nkind = \"k\"\n{options}")).unwrap()
    }

    #[test]
    fn a_feed_says_what_it_reads_from_its_options() {
        assert_eq!(
            feed_about(&feed("days = 14"), "Notifications"),
            "Notifications of the last 14 days"
        );
        assert_eq!(
            feed_about(
                &feed("owner = \"acme\"\nnumber = 3\nstatus_field = \"Status\""),
                "A project's board"
            ),
            "Project board acme/3, by Status"
        );
        assert_eq!(feed_about(&feed(""), "To-do items"), "To-do items");
        assert_eq!(
            feed_about(&feed("search = \"is:open assignee:@me\""), "An issue search"),
            "Issues matching is:open assignee:@me"
        );
        assert_eq!(
            feed_about(&feed(""), "Merge requests assigned to you"),
            "Merge requests assigned to you",
            "a feed without options says what it is"
        );
    }

    #[test]
    fn a_test_says_how_long_ago_it_was() {
        let now = Timestamp(3 * 3_600_000);
        assert_eq!(tested(now, now), "tested just now");
        assert_eq!(tested(Timestamp(now.0 - 5 * 60_000), now), "tested 5 min ago");
        assert_eq!(tested(Timestamp(0), now), "tested 3 h ago");
    }
}
