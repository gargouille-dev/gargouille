//! Finding the items a text names: each kind recognises its own links and references
//! ([`SourceKind::find_references`]); [`find_references`]
//! asks every kind and merges their answers. Nothing here knows a kind by name.

use std::ops::Range;
use std::sync::Arc;

use gargouille_model::{Container, ItemKey, ItemRef};

use crate::SourceKind;

/// A configured connection's host, by kind: where a bare `owner/repo#12` may live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceHost {
    /// The kind's id: `github`.
    pub kind: String,
    /// The host, lower case: `github.com`.
    pub host: String,
}

/// What a text is read against: a bare `#12` means something only in a repository, `KEY-12` only
/// when `KEY` is a known project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReferenceContext {
    /// Where bare references are read: the repository of the item the text is about, a session's
    /// only one. `None` when there is none, or no telling which: they are then not read.
    pub home: Option<Container>,
    /// The configured connections' hosts.
    pub hosts: Vec<SourceHost>,
    /// The containers items are known in.
    pub containers: Vec<Container>,
}

impl ReferenceContext {
    /// The hosts of `kind`, the configured ones first, then `default` when none is.
    #[must_use]
    pub fn hosts_of(&self, kind: &str, default: &str) -> Vec<String> {
        let hosts: Vec<String> = self
            .hosts
            .iter()
            .filter(|host| host.kind == kind)
            .map(|host| host.host.clone())
            .collect();
        if hosts.is_empty() {
            vec![default.to_owned()]
        } else {
            hosts
        }
    }

    /// The home, when it is of `kind`.
    #[must_use]
    pub fn home_of(&self, kind: &str) -> Option<&Container> {
        self.home.as_ref().filter(|home| home.kind == kind)
    }
}

/// A span of a text naming an item: its byte range, and the items it may be, likeliest first (a
/// GitHub `#12` is an issue or a pull request; `acme/widget#12` may be on GitHub or GitLab).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Where, in bytes.
    pub range: Range<usize>,
    /// What, likeliest first.
    pub candidates: Vec<ItemKey>,
}

/// The items `text` names, by asking every kind: spans in order, without overlap. Where kinds
/// find the same span, their candidates are merged, the home's kind first; where spans overlap,
/// the longest wins (a link over a reference inside it).
#[must_use]
pub fn find_references(kinds: &[Arc<dyn SourceKind>], text: &str, context: &ReferenceContext) -> Vec<Found> {
    let mut all: Vec<(Found, bool)> = kinds
        .iter()
        .flat_map(|kind| {
            let home = context.home_of(kind.id()).is_some();
            kind.find_references(text, context)
                .into_iter()
                .map(move |found| (found, home))
        })
        .collect();
    // Longest first, then the home's kind first, so merging keeps the best order.
    all.sort_by(|(a, a_home), (b, b_home)| {
        (b.range.len(), b_home, std::cmp::Reverse(a.range.start)).cmp(&(
            a.range.len(),
            a_home,
            std::cmp::Reverse(b.range.start),
        ))
    });
    let mut kept: Vec<Found> = Vec::new();
    for (found, _) in all {
        if let Some(same) = kept.iter_mut().find(|kept| kept.range == found.range) {
            for candidate in found.candidates {
                if !same.candidates.contains(&candidate) {
                    same.candidates.push(candidate);
                }
            }
        } else if !kept
            .iter()
            .any(|kept| kept.range.start < found.range.end && found.range.start < kept.range.end)
        {
            kept.push(found);
        }
    }
    kept.retain(|found| !found.candidates.is_empty());
    kept.sort_by_key(|found| found.range.start);
    kept
}

/// How `key` is written, by its kind among `kinds` ([`SourceKind::reference`]); a kind this
/// build does not know writes it [plainly](plain_reference).
#[must_use]
pub fn reference(kinds: &[Arc<dyn SourceKind>], key: &ItemKey) -> String {
    kinds
        .iter()
        .find(|kind| kind.id() == key.kind())
        .map_or_else(|| plain_reference(key), |kind| kind.reference(key))
}

/// `key` written the most common way, without its source and host: `owner/repo#12` for an issue,
/// a pull request and a stack alike, a ticket's own key. What [`SourceKind::reference`] does unless a
/// kind writes otherwise.
#[must_use]
pub fn plain_reference(key: &ItemKey) -> String {
    match key.item() {
        ItemRef::Issue(number) | ItemRef::Change(number) | ItemRef::Stack(number) => format!("{}#{number}", key.path()),
        ItemRef::Ticket(ticket) => ticket.clone(),
    }
}

/// The links (`https://…`, `http://…`) of `text`, with their ranges: what a kind's
/// [`SourceKind::parse_link`] is tried on.
pub fn links(text: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    text.match_indices("http").filter_map(move |(start, _)| {
        let rest = &text[start..];
        if !(rest.starts_with("https://") || rest.starts_with("http://")) {
            return None;
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`'))
            .unwrap_or(rest.len());
        Some((start..start + trimmed(&rest[..end]).len(), trimmed(&rest[..end])))
    })
}

/// `link` without the sentence's punctuation after it, nor a closing bracket it did not open
/// (`(see https://x)` ends at `x`; `https://w.org/a_(b)` keeps its own).
fn trimmed(link: &str) -> &str {
    let mut link = link;
    loop {
        let shorter = link.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let unopened = |close: char, open: char| {
            shorter.ends_with(close) && shorter.matches(close).count() > shorter.matches(open).count()
        };
        let shorter = if unopened(')', '(') || unopened(']', '[') {
            &shorter[..shorter.len() - 1]
        } else {
            shorter
        };
        if shorter.len() == link.len() {
            return link;
        }
        link = shorter;
    }
}

/// Whether the character before `start` in `text` lets a reference start there: the text's
/// start, or not a letter, digit, `/`, `_`, `-` or `.` (so `acme/widget#12` is not read as
/// `#12`).
#[must_use]
pub fn starts_reference(text: &str, start: usize) -> bool {
    text[..start]
        .chars()
        .next_back()
        .is_none_or(|before| !(before.is_alphanumeric() || matches!(before, '/' | '_' | '-' | '.')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_http_or_https_and_end_before_what_closes_them() {
        let found = |text: &'static str| links(text).map(|(_, link)| link).collect::<Vec<_>>();
        assert_eq!(
            found("see http://a.example/x and https://b.example/y."),
            ["http://a.example/x", "https://b.example/y"]
        );
        assert_eq!(found("(see https://a.example/x)"), ["https://a.example/x"]);
        assert_eq!(found("https://w.example/a_(b)"), ["https://w.example/a_(b)"]);
        assert_eq!(found("[https://a.example/x]!"), ["https://a.example/x"]);
        assert_eq!(found("an httpserver, not a link"), Vec::<&str>::new());
    }
    use crate::{ConnectionConfig, Connector, FeedKind, Result, Secrets};
    use gargouille_model::SourceIdentity;

    /// A kind finding `acme/widget#12` as an issue on its own kind, and a link around it.
    struct Kind(&'static str);

    impl SourceKind for Kind {
        fn id(&self) -> &'static str {
            self.0
        }
        fn feed_kinds(&self) -> &'static [FeedKind] {
            &[]
        }
        fn connect(&self, _: &ConnectionConfig, _: &dyn Secrets) -> Result<Arc<dyn Connector>> {
            unimplemented!("not read")
        }
        fn identity(&self) -> SourceIdentity {
            SourceIdentity {
                id: self.0,
                name: self.0,
                mark: b"",
                color_light: 0,
                color_dark: 0,
                reactions: &[],
            }
        }
        fn find_references(&self, text: &str, _: &ReferenceContext) -> Vec<Found> {
            let mut found = Vec::new();
            if let Some(start) = text.find("acme/widget#12") {
                found.push(Found {
                    range: start..start + 14,
                    candidates: vec![ItemKey::issue(self.0, "host", "acme/widget", 12)],
                });
            }
            if let Some(start) = text.find("https://") {
                found.push(Found {
                    range: start..text.len(),
                    candidates: vec![ItemKey::change(self.0, "host", "acme/widget", 12)],
                });
            }
            found
        }
    }

    fn kinds() -> Vec<Arc<dyn SourceKind>> {
        vec![Arc::new(Kind("one")), Arc::new(Kind("two"))]
    }

    #[test]
    fn kinds_finding_the_same_span_merge_their_candidates_home_first() {
        let context = ReferenceContext {
            home: Some(ItemKey::issue("two", "host", "x/y", 1).into()),
            ..ReferenceContext::default()
        };
        let found = find_references(&kinds(), "see acme/widget#12", &context);
        assert_eq!(found.len(), 1);
        let kinds: Vec<&str> = found[0].candidates.iter().map(ItemKey::kind).collect();
        assert_eq!(kinds, ["two", "one"]);
    }

    #[test]
    fn a_longer_span_wins_over_one_inside_it() {
        let text = "https://host/acme/widget#12";
        let found = find_references(&kinds(), text, &ReferenceContext::default());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].range, 0..text.len());
    }

    #[test]
    fn links_stop_at_space_and_sentence_punctuation() {
        let text = "See https://example.com/a/b, then (https://example.com/c).";
        let found: Vec<&str> = links(text).map(|(_, link)| link).collect();
        assert_eq!(found, ["https://example.com/a/b", "https://example.com/c"]);
        let (range, _) = links(text).next().unwrap();
        assert_eq!(&text[range], "https://example.com/a/b");
    }

    #[test]
    fn a_reference_starts_after_a_space_or_a_bracket_only() {
        assert!(starts_reference("#12", 0));
        assert!(starts_reference("see #12", 4));
        assert!(starts_reference("(#12)", 1));
        assert!(!starts_reference("widget#12", 6));
        assert!(!starts_reference("a/b#12", 3));
    }

    #[test]
    fn a_key_is_written_by_its_kind_plainly_by_default() {
        let kinds = kinds();
        let change = ItemKey::change("one", "host", "acme/widget", 12);
        assert_eq!(
            reference(&kinds, &change),
            "acme/widget#12",
            "a pull request, as GitHub writes it"
        );
        assert_eq!(
            reference(&kinds, &ItemKey::issue("two", "host", "acme/widget", 3)),
            "acme/widget#3"
        );
        assert_eq!(reference(&kinds, &ItemKey::ticket("one", "host", "KEY-7")), "KEY-7");
        assert_eq!(
            reference(&kinds, &ItemKey::change("unknown", "host", "acme/widget", 5)),
            "acme/widget#5",
            "a kind this build does not know: plainly"
        );
    }
}
