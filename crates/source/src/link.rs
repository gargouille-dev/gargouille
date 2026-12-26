//! Reading a link: what a kind's [`SourceKind::parse_link`] is made of, and asking every kind.

use std::sync::Arc;

use gargouille_model::ItemLink;

use crate::{Found, SourceKind, links};

/// The item `url` links to and what it points at there, by the first of `kinds` it belongs to.
#[must_use]
pub fn parse_link(kinds: &[Arc<dyn SourceKind>], url: &str) -> Option<ItemLink> {
    kinds.iter().find_map(|kind| kind.parse_link(url))
}

/// The items of `kind` that `text` links to, each where its link is.
pub fn linked_items<K: SourceKind + ?Sized>(kind: &K, text: &str) -> Vec<Found> {
    links(text)
        .filter_map(|(range, url)| {
            kind.parse_link(url).map(|link| Found {
                range,
                candidates: vec![link.key],
            })
        })
        .collect()
}

/// What follows an item in its link (`/files?w=1#r12` after a pull request's number), as written:
/// nothing is decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkTail<'a> {
    path: &'a str,
    query: &'a str,
    fragment: &'a str,
}

impl<'a> LinkTail<'a> {
    /// The segment `text` starts with (an item's number, a ticket's key), and what follows it.
    #[must_use]
    pub fn after_segment(text: &'a str) -> (&'a str, Self) {
        let (segment, tail) = text.split_at(text.find(['/', '?', '#']).unwrap_or(text.len()));
        let (tail, fragment) = tail.split_once('#').unwrap_or((tail, ""));
        let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
        (segment, Self { path, query, fragment })
    }

    /// Its path's segments, a trailing slash or not.
    #[must_use]
    pub fn segments(&self) -> Vec<&'a str> {
        let path = self.path.strip_prefix('/').unwrap_or(self.path);
        let path = path.strip_suffix('/').unwrap_or(path);
        if path.is_empty() {
            Vec::new()
        } else {
            path.split('/').collect()
        }
    }

    /// The value of its query's first parameter `name`.
    #[must_use]
    pub fn parameter(&self, name: &str) -> Option<&'a str> {
        self.query
            .split('&')
            .filter_map(|parameter| parameter.split_once('='))
            .find_map(|(key, value)| (key == name).then_some(value))
    }

    /// Its fragment, without the `#`; empty when it has none.
    #[must_use]
    pub fn fragment(&self) -> &'a str {
        self.fragment
    }
}

/// `text` when it is an id as the sources number their comments and reviews: the decimal digits
/// of a number, nothing else.
#[must_use]
pub fn number_id(text: &str) -> Option<String> {
    let id = text.parse::<u64>().ok()?.to_string();
    (id == text).then_some(id)
}

/// `bytes` in lower-case hexadecimal, as the sources write a digest.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_is_what_follows_the_segment() {
        let (number, tail) = LinkTail::after_segment("12/files/abc/?w=1&diff=split&w=2#r5?x=1#y");
        assert_eq!(number, "12");
        assert_eq!(tail.segments(), ["files", "abc"]);
        assert_eq!(tail.parameter("w"), Some("1"));
        assert_eq!(tail.parameter("diff"), Some("split"));
        assert_eq!(tail.parameter("x"), None, "the fragment is no query");
        assert_eq!(tail.fragment(), "r5?x=1#y");
    }

    #[test]
    fn a_tail_may_lack_any_part() {
        for (text, segments, fragment) in [
            ("12", 0, ""),
            ("12/", 0, ""),
            ("12#a/b", 0, "a/b"),
            ("12?a=/b/c", 0, ""),
            ("12/#a", 0, "a"),
            ("12/files", 1, ""),
            ("12//files", 2, ""),
        ] {
            let (number, tail) = LinkTail::after_segment(text);
            assert_eq!(number, "12", "{text}");
            assert_eq!(tail.segments().len(), segments, "{text}");
            assert_eq!(tail.fragment(), fragment, "{text}");
        }
        assert_eq!(LinkTail::after_segment("").0, "");
    }

    #[test]
    fn an_id_is_a_number_as_it_is_written() {
        assert_eq!(number_id("8011390040").as_deref(), Some("8011390040"));
        for text in [
            "",
            "+1",
            "-1",
            "007",
            "1a",
            "1 ",
            "1%20",
            "\u{661}",
            "99999999999999999999",
        ] {
            assert_eq!(number_id(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_digest_is_written_in_lower_case_hexadecimal() {
        assert_eq!(hex(&[0, 10, 255]), "000aff");
    }
}
