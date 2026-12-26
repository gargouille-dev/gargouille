//! Jira's references in a text: its links, and `KEY-12` where `KEY` is a project known on a
//! configured Jira: a bare `UTF-8` or `SHA-256` is not a ticket.

use std::sync::LazyLock;

use gargouille_model::ItemKey;
use gargouille_source::{Found, ReferenceContext, SourceKind, linked_items, starts_reference};
use regex::Regex;

use crate::KIND;

static TICKET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b([A-Z][A-Z0-9_]+)-([0-9]+)\b").expect("a valid pattern"));

pub(crate) fn find(kind: &dyn SourceKind, text: &str, context: &ReferenceContext) -> Vec<Found> {
    let mut found = linked_items(kind, text);
    for capture in TICKET.captures_iter(text) {
        let whole = capture.get(0).expect("the whole match");
        if !starts_reference(text, whole.start()) {
            continue;
        }
        let project = &capture[1];
        let candidates: Vec<ItemKey> = context
            .containers
            .iter()
            .filter(|container| container.kind == KIND && container.path == project)
            .map(|container| ItemKey::ticket(KIND, &container.host, whole.as_str()))
            .collect();
        if !candidates.is_empty() {
            found.push(Found {
                range: whole.range(),
                candidates,
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use gargouille_model::Container;

    use super::*;
    use crate::Jira;

    fn context() -> ReferenceContext {
        ReferenceContext {
            containers: vec![Container {
                kind: KIND.into(),
                host: "issues.acme.com".into(),
                path: "KEY".into(),
            }],
            ..ReferenceContext::default()
        }
    }

    fn spans(text: &str, context: &ReferenceContext) -> Vec<(String, Vec<String>)> {
        find(&Jira, text, context)
            .into_iter()
            .map(|found| {
                (
                    text[found.range].to_owned(),
                    found.candidates.iter().map(ToString::to_string).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn a_known_project_key_is_a_ticket() {
        assert_eq!(
            spans("part of KEY-1288.", &context()),
            [("KEY-1288".to_owned(), vec!["jira:issues.acme.com/KEY-1288".to_owned()])]
        );
    }

    #[test]
    fn an_unknown_prefix_is_not_a_ticket() {
        assert_eq!(
            spans("encoded as UTF-8, hashed with SHA-256, fixes CVE-2026-1234", &context()),
            []
        );
    }

    #[test]
    fn a_link_is_a_ticket_without_knowing_the_project() {
        let found = spans("https://issues.acme.com/browse/OTHER-7", &ReferenceContext::default());
        assert_eq!(found[0].1, ["jira:issues.acme.com/OTHER-7"]);
    }

    #[test]
    fn a_ticket_is_written_as_its_key_and_read_back() {
        let key = ItemKey::ticket(KIND, "issues.acme.com", "KEY-7");
        let written = Jira.reference(&key);
        assert_eq!(written, "KEY-7");
        let found = Jira.find_references(&written, &context());
        assert_eq!(found.len(), 1, "{written}");
        assert_eq!(found[0].range, 0..written.len());
        assert_eq!(found[0].candidates, [key]);
    }
}
