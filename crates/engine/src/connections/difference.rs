//! What differs between two configurations: which connections and feeds begin, begin again and end.
//! What is in neither list goes on as it is.

use std::collections::{HashMap, HashSet};

use gargouille_source::{ConnectionConfig, FeedConfig};

use crate::SourcesConfig;

/// What a new configuration changes, by id.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Difference {
    pub(crate) connections: Changes,
    /// The feeds of a connection connected again are changed too: they read through it.
    pub(crate) feeds: Changes,
}

/// What is in the new configuration only, in both but not the same, in the old one only: each in
/// its configuration's order.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub(crate) added: Vec<String>,
    pub(crate) changed: Vec<String>,
    pub(crate) removed: Vec<String>,
}

impl Difference {
    /// What going from `old` to `new` changes; the connections `again` are connected again even if
    /// they say the same (a token of theirs was written).
    pub(crate) fn between(old: &SourcesConfig, new: &SourcesConfig, again: &HashSet<String>) -> Self {
        let connections = Changes::between(
            &old.connections,
            &new.connections,
            |connection| &connection.id,
            |old, new| !again.contains(&new.id) && connects_the_same(old, new),
        );
        let feeds = Changes::between(
            &old.feeds,
            &new.feeds,
            |feed: &FeedConfig| &feed.id,
            |old, new| old == new && !connections.changed.contains(&new.connection),
        );
        Self { connections, feeds }
    }
}

impl Changes {
    fn between<T>(old: &[T], new: &[T], id: impl Fn(&T) -> &String, same: impl Fn(&T, &T) -> bool) -> Self {
        let before: HashMap<&String, &T> = old.iter().map(|old| (id(old), old)).collect();
        let after: HashSet<&String> = new.iter().map(&id).collect();
        let mut changes = Self {
            removed: old.iter().map(&id).filter(|id| !after.contains(id)).cloned().collect(),
            ..Self::default()
        };
        for new in new {
            match before.get(id(new)) {
                None => changes.added.push(id(new).clone()),
                Some(old) if !same(old, new) => changes.changed.push(id(new).clone()),
                Some(_) => {}
            }
        }
        changes
    }

    /// Those that begin: added, or changed.
    pub(crate) fn begun(&self) -> impl Iterator<Item = &String> {
        self.added.iter().chain(&self.changed)
    }

    /// Those that end: removed, or changed (what they were).
    pub(crate) fn ended(&self) -> impl Iterator<Item = &String> {
        self.removed.iter().chain(&self.changed)
    }
}

/// Whether both connect to the same place the same way. The default views hidden are the feeds'
/// matter: hiding one connects nothing again.
fn connects_the_same(old: &ConnectionConfig, new: &ConnectionConfig) -> bool {
    let ConnectionConfig {
        id,
        kind,
        url,
        auth,
        hidden_views: _,
        options,
    } = old;
    (id, kind, url, auth, options) == (&new.id, &new.kind, &new.url, &new.auth, &new.options)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two connections, each with a feed.
    const TWO: &str = r#"
        version = 1
        [[connection]]
        id = "a"
        kind = "fake"
        url = "https://a.example.com"
        [[connection]]
        id = "b"
        kind = "fake"
        url = "https://b.example.com"
        [[feed]]
        id = "a-inbox"
        connection = "a"
        kind = "notifications"
        [[feed]]
        id = "b-inbox"
        connection = "b"
        kind = "notifications"
    "#;

    fn config(text: &str) -> SourcesConfig {
        SourcesConfig::parse(text).unwrap()
    }

    fn between(old: &str, new: &str) -> Difference {
        Difference::between(&config(old), &config(new), &HashSet::new())
    }

    fn changes(added: &[&str], changed: &[&str], removed: &[&str]) -> Changes {
        let owned = |ids: &[&str]| ids.iter().map(|&id| id.to_owned()).collect();
        Changes {
            added: owned(added),
            changed: owned(changed),
            removed: owned(removed),
        }
    }

    #[test]
    fn the_same_configuration_changes_nothing_whatever_its_order() {
        assert_eq!(between(TWO, TWO), Difference::default());
        let mut reversed = config(TWO);
        reversed.connections.reverse();
        reversed.feeds.reverse();
        assert_eq!(
            Difference::between(&config(TWO), &reversed, &HashSet::new()),
            Difference::default()
        );
    }

    #[test]
    fn a_connection_comes_and_goes_with_its_feeds() {
        let all = between("version = 1", TWO);
        assert_eq!(all.connections, changes(&["a", "b"], &[], &[]));
        assert_eq!(all.feeds, changes(&["a-inbox", "b-inbox"], &[], &[]));

        let mut without = config(TWO);
        without.connections.remove(0);
        without.feeds.remove(0);
        let gone = Difference::between(&config(TWO), &without, &HashSet::new());
        assert_eq!(gone.connections, changes(&[], &[], &["a"]));
        assert_eq!(gone.feeds, changes(&[], &[], &["a-inbox"]));
    }

    #[test]
    fn a_connection_changed_begins_again_with_its_feeds_only() {
        let moved = between(TWO, &TWO.replace("https://a.", "https://other."));
        assert_eq!(moved.connections, changes(&[], &["a"], &[]));
        assert_eq!(moved.feeds, changes(&[], &["a-inbox"], &[]));
    }

    #[test]
    fn a_connection_whose_token_was_written_begins_again_though_it_says_the_same() {
        let again = HashSet::from(["b".to_owned(), "nowhere".to_owned()]);
        let written = Difference::between(&config(TWO), &config(TWO), &again);
        assert_eq!(written.connections, changes(&[], &["b"], &[]));
        assert_eq!(written.feeds, changes(&[], &["b-inbox"], &[]));
    }

    #[test]
    fn a_feed_changed_leaves_its_connection_alone() {
        let renamed = between(
            TWO,
            &TWO.replace("id = \"a-inbox\"", "id = \"a-inbox\"\nname = \"Inbox\""),
        );
        assert_eq!(renamed.connections, Changes::default());
        assert_eq!(renamed.feeds, changes(&[], &["a-inbox"], &[]));

        // Read through the other connection from now on.
        let mut moved = config(TWO);
        moved.feeds[0].connection = "b".to_owned();
        let moved = Difference::between(&config(TWO), &moved, &HashSet::new());
        assert_eq!(moved.connections, Changes::default());
        assert_eq!(moved.feeds, changes(&[], &["a-inbox"], &[]));
    }

    #[test]
    fn hiding_a_default_view_connects_nothing_again() {
        let mut hidden = config(TWO);
        hidden.connections[0].hidden_views.push("mine".to_owned());
        assert_eq!(
            Difference::between(&config(TWO), &hidden, &HashSet::new()),
            Difference::default()
        );
    }
}
