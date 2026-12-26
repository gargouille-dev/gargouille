use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ItemType;

/// What an item is about, independent of the connection that read it: the same pull request seen
/// by two feeds is one item.
///
/// Its text form is canonical, stable, and keys the user's data (done marks, corrections…):
///
/// | Item | Text |
/// |---|---|
/// | issue | `github:github.com/acme/widget#12` |
/// | pull or merge request | `gitlab:gitlab.acme.com/group/app!34` |
/// | ticket | `jira:issues.redhat.com/OCPBUGS-1` |
/// | stack of changes | `github:github.com/acme/widget^56` |
///
/// The `!` for changes is the canonical marker for every kind (GitHub shows `#12` for a pull
/// request too); how a key is *displayed* is the kind's business.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemKey {
    kind: String,
    host: String,
    path: String,
    item: ItemRef,
}

/// Which item, within its container.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ItemRef {
    /// An issue, by number.
    Issue(u64),
    /// A pull request or merge request, by number.
    Change(u64),
    /// A ticket, by its key (`OCPBUGS-1`); its container is the key's own prefix.
    Ticket(String),
    /// A stack of changes, by its own number.
    Stack(u64),
}

/// What items are in: a repository, a project, a Jira project key. A bare reference (`#12`) means
/// something only in one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Container {
    /// The kind's id: `github`.
    pub kind: String,
    /// The host: `github.com`.
    pub host: String,
    /// Its path: `acme/widget`, `group/project`, `KEY`.
    pub path: String,
}

impl Container {
    /// Whether `other` is the same one, however its path's case is written (a clone's remote may
    /// not write it as the forge does).
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        self.kind == other.kind && self.host == other.host && self.path.eq_ignore_ascii_case(&other.path)
    }
}

impl From<&ItemKey> for Container {
    /// The container `key` is in ([`ItemKey::container`]).
    fn from(key: &ItemKey) -> Self {
        Self {
            kind: key.kind.clone(),
            host: key.host.clone(),
            path: key.container().to_owned(),
        }
    }
}

impl From<ItemKey> for Container {
    fn from(key: ItemKey) -> Self {
        Self::from(&key)
    }
}

/// A key that does not follow the canonical text form.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not an item key: {text:?} ({reason})")]
pub struct KeyError {
    text: String,
    reason: &'static str,
}

impl ItemKey {
    /// An issue in `path` (`acme/widget`) on `host`.
    #[must_use]
    pub fn issue(kind: &str, host: &str, path: &str, number: u64) -> Self {
        Self::new(kind, host, path, ItemRef::Issue(number))
    }

    /// A pull or merge request in `path` on `host`.
    #[must_use]
    pub fn change(kind: &str, host: &str, path: &str, number: u64) -> Self {
        Self::new(kind, host, path, ItemRef::Change(number))
    }

    /// A ticket (`OCPBUGS-1`) on `host`.
    #[must_use]
    pub fn ticket(kind: &str, host: &str, key: &str) -> Self {
        Self::new(kind, host, "", ItemRef::Ticket(key.to_owned()))
    }

    /// A stack of changes in `path` on `host`: changes each made on the one before.
    #[must_use]
    pub fn stack(kind: &str, host: &str, path: &str, number: u64) -> Self {
        Self::new(kind, host, path, ItemRef::Stack(number))
    }

    fn new(kind: &str, host: &str, path: &str, item: ItemRef) -> Self {
        Self {
            kind: kind.to_owned(),
            host: host.to_owned(),
            path: path.to_owned(),
            item,
        }
    }

    /// The source kind: `github`, `gitlab`, `jira`.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The host: `github.com`, `gitlab.acme.com`.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The container: `acme/widget`, `group/sub/app`; empty for tickets.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// What holds it: its path (`acme/widget`), or a ticket's project, its key's prefix
    /// (`OCPBUGS` of `OCPBUGS-1`; the whole key when it has none).
    #[must_use]
    pub fn container(&self) -> &str {
        match &self.item {
            ItemRef::Ticket(ticket) => ticket.split('-').next().unwrap_or(ticket),
            ItemRef::Issue(_) | ItemRef::Change(_) | ItemRef::Stack(_) => &self.path,
        }
    }

    /// Which item in the container.
    #[must_use]
    pub fn item(&self) -> &ItemRef {
        &self.item
    }

    /// What it names, as far as the key says, before the item is read: a merge request is written
    /// as a change like a pull request, and is said to be one.
    #[must_use]
    pub fn item_type(&self) -> ItemType {
        match self.item {
            ItemRef::Issue(_) => ItemType::Issue,
            ItemRef::Change(_) => ItemType::PullRequest,
            ItemRef::Ticket(_) => ItemType::Ticket,
            ItemRef::Stack(_) => ItemType::Stack,
        }
    }
}

impl fmt::Display for ItemKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { kind, host, path, item } = self;
        match item {
            ItemRef::Issue(number) => write!(f, "{kind}:{host}/{path}#{number}"),
            ItemRef::Change(number) => write!(f, "{kind}:{host}/{path}!{number}"),
            ItemRef::Ticket(key) => write!(f, "{kind}:{host}/{key}"),
            ItemRef::Stack(number) => write!(f, "{kind}:{host}/{path}^{number}"),
        }
    }
}

impl FromStr for ItemKey {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let error = |reason| KeyError {
            text: text.to_owned(),
            reason,
        };
        let (kind, rest) = text.split_once(':').ok_or_else(|| error("no kind"))?;
        let (host, rest) = rest.split_once('/').ok_or_else(|| error("no host"))?;
        if kind.is_empty() || host.is_empty() || rest.is_empty() {
            return Err(error("empty part"));
        }
        let numbered = |marker: char| {
            rest.rsplit_once(marker).map(|(path, number)| {
                let number = number.parse::<u64>().map_err(|_| error("not a number"))?;
                if path.is_empty() {
                    return Err(error("no container"));
                }
                Ok((path, number))
            })
        };
        let item_ref_and_path = if let Some(parsed) = numbered('#') {
            let (path, number) = parsed?;
            (ItemRef::Issue(number), path)
        } else if let Some(parsed) = numbered('!') {
            let (path, number) = parsed?;
            (ItemRef::Change(number), path)
        } else if let Some(parsed) = numbered('^') {
            let (path, number) = parsed?;
            (ItemRef::Stack(number), path)
        } else if rest.contains('/') {
            return Err(error("a container without an item"));
        } else {
            (ItemRef::Ticket(rest.to_owned()), "")
        };
        let (item, path) = item_ref_and_path;
        Ok(Self::new(kind, host, path, item))
    }
}

impl Serialize for ItemKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ItemKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_says_what_it_names() {
        assert_eq!(ItemKey::issue("k", "h", "a/b", 1).item_type(), ItemType::Issue);
        assert_eq!(ItemKey::change("k", "h", "a/b", 1).item_type(), ItemType::PullRequest);
        assert_eq!(ItemKey::ticket("k", "h", "AB-1").item_type(), ItemType::Ticket);
        assert_eq!(ItemKey::stack("k", "h", "a/b", 1).item_type(), ItemType::Stack);
    }

    #[test]
    fn a_container_is_the_path_or_a_tickets_project() {
        assert_eq!(
            ItemKey::issue("github", "github.com", "acme/widget", 1).container(),
            "acme/widget"
        );
        assert_eq!(
            ItemKey::stack("github", "github.com", "acme/widget", 1).container(),
            "acme/widget"
        );
        assert_eq!(
            ItemKey::ticket("jira", "issues.example.com", "KAFKA-12").container(),
            "KAFKA"
        );
        assert_eq!(ItemKey::ticket("jira", "issues.example.com", "ODD").container(), "ODD");
    }

    #[test]
    fn a_container_is_the_same_whatever_its_paths_case() {
        let widget = Container::from(ItemKey::issue("github", "github.com", "acme/widget", 1));
        assert_eq!(widget, ItemKey::change("github", "github.com", "acme/widget", 2).into());
        let with = |host: &str, path: &str| Container::from(ItemKey::issue("github", host, path, 1));
        assert!(widget.is(&with("github.com", "Acme/Widget")));
        assert!(!widget.is(&with("github.com", "acme/gadget")));
        assert!(!widget.is(&with("github.acme.com", "acme/widget")));
    }

    #[test]
    fn keys_round_trip_through_text() {
        for (key, text) in [
            (
                ItemKey::issue("github", "github.com", "acme/widget", 12),
                "github:github.com/acme/widget#12",
            ),
            (
                ItemKey::change("gitlab", "gitlab.acme.com", "group/sub/app", 34),
                "gitlab:gitlab.acme.com/group/sub/app!34",
            ),
            (
                ItemKey::ticket("jira", "issues.redhat.com", "OCPBUGS-1"),
                "jira:issues.redhat.com/OCPBUGS-1",
            ),
            (
                ItemKey::stack("github", "github.com", "acme/widget", 56),
                "github:github.com/acme/widget^56",
            ),
        ] {
            assert_eq!(key.to_string(), text);
            assert_eq!(text.parse::<ItemKey>().unwrap(), key);
        }
    }

    #[test]
    fn the_same_number_as_issue_and_change_are_different_items() {
        let issue: ItemKey = "github:github.com/acme/widget#7".parse().unwrap();
        let change: ItemKey = "github:github.com/acme/widget!7".parse().unwrap();
        assert_ne!(issue, change);
    }

    #[test]
    fn malformed_keys_are_refused() {
        for text in [
            "",
            "github",
            "github:",
            ":github.com/acme/widget#1",
            "github:github.com",
            "github:github.com/acme/widget#x",
            "github:github.com/#1",
            "github:github.com/^1",
            "github:github.com/acme/widget^x",
            "github:github.com/acme/widget",
        ] {
            assert!(text.parse::<ItemKey>().is_err(), "{text:?} was accepted");
        }
    }

    #[test]
    fn keys_serialize_as_their_text() {
        let key = ItemKey::change("github", "github.com", "acme/widget", 3);
        let json = serde_json::to_string(&key).unwrap();
        assert_eq!(json, "\"github:github.com/acme/widget!3\"");
        assert_eq!(serde_json::from_str::<ItemKey>(&json).unwrap(), key);
    }
}
