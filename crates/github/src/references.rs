//! GitHub's references in a text: its links, `owner/repo#12`, and `#12` in the home repository.
//! A number is an issue, a pull request or a stack of them, which GitHub's text does not tell
//! apart: all are candidates, the issue first.

use std::sync::LazyLock;

use gargouille_model::ItemKey;
use gargouille_source::{Found, ReferenceContext, SourceKind, linked_items, starts_reference};
use regex::Regex;

use crate::KIND;

static QUALIFIED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z0-9][A-Za-z0-9-]*)/([A-Za-z0-9_.-]+)#([0-9]+)\b").expect("a valid pattern"));
static BARE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#([0-9]+)\b").expect("a valid pattern"));

/// An issue, a pull request or a stack numbered `number` in `path` on `host`.
fn numbered(host: &str, path: &str, number: u64) -> Vec<ItemKey> {
    vec![
        ItemKey::issue(KIND, host, path, number),
        ItemKey::change(KIND, host, path, number),
        ItemKey::stack(KIND, host, path, number),
    ]
}

pub(crate) fn find(kind: &dyn SourceKind, text: &str, context: &ReferenceContext) -> Vec<Found> {
    let mut found = linked_items(kind, text);
    for capture in QUALIFIED.captures_iter(text) {
        let whole = capture.get(0).expect("the whole match");
        if !starts_reference(text, whole.start()) {
            continue;
        }
        let Ok(number) = capture[3].parse() else { continue };
        let path = format!("{}/{}", &capture[1], &capture[2]);
        let candidates = context
            .hosts_of(KIND, "github.com")
            .iter()
            .flat_map(|host| numbered(host, &path, number))
            .collect();
        found.push(Found {
            range: whole.range(),
            candidates,
        });
    }
    if let Some(home) = context.home_of(KIND) {
        for capture in BARE.captures_iter(text) {
            let whole = capture.get(0).expect("the whole match");
            if !starts_reference(text, whole.start()) {
                continue;
            }
            let Ok(number) = capture[1].parse() else { continue };
            found.push(Found {
                range: whole.range(),
                candidates: numbered(&home.host, &home.path, number),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use gargouille_model::Container;
    use gargouille_source::SourceHost;

    use super::*;
    use crate::GitHub;

    fn spans(text: &str, context: &ReferenceContext) -> Vec<(String, Vec<String>)> {
        find(&GitHub, text, context)
            .into_iter()
            .map(|found| {
                (
                    text[found.range].to_owned(),
                    found.candidates.iter().map(ToString::to_string).collect(),
                )
            })
            .collect()
    }

    fn home() -> ReferenceContext {
        ReferenceContext {
            home: Some(ItemKey::change(KIND, "github.com", "acme/widget", 42).into()),
            ..ReferenceContext::default()
        }
    }

    #[test]
    fn a_link_is_one_item() {
        let found = spans(
            "Fixed in https://github.com/acme/widget/pull/7.",
            &ReferenceContext::default(),
        );
        assert_eq!(
            found,
            [(
                "https://github.com/acme/widget/pull/7".to_owned(),
                vec!["github:github.com/acme/widget!7".to_owned()]
            )]
        );
    }

    #[test]
    fn a_qualified_reference_is_an_issue_a_pull_request_or_a_stack() {
        let found = spans("see acme/widget#12", &ReferenceContext::default());
        assert_eq!(
            found,
            [(
                "acme/widget#12".to_owned(),
                vec![
                    "github:github.com/acme/widget#12".to_owned(),
                    "github:github.com/acme/widget!12".to_owned(),
                    "github:github.com/acme/widget^12".to_owned()
                ]
            )]
        );
    }

    #[test]
    fn a_bare_number_is_read_in_the_home_repository_only() {
        assert_eq!(spans("closes #3", &ReferenceContext::default()), []);
        let found = spans("closes #3", &home());
        assert_eq!(found[0].0, "#3");
        assert_eq!(found[0].1[0], "github:github.com/acme/widget#3");
    }

    #[test]
    fn a_number_inside_a_word_or_a_qualified_reference_is_not_bare() {
        let found = spans("issue#4 and acme/widget#5", &home());
        assert_eq!(
            found.iter().map(|(span, _)| span.as_str()).collect::<Vec<_>>(),
            ["acme/widget#5"]
        );
    }

    #[test]
    fn qualified_references_go_to_the_configured_hosts() {
        let context = ReferenceContext {
            hosts: vec![SourceHost {
                kind: KIND.into(),
                host: "acme.ghe.com".into(),
            }],
            ..ReferenceContext::default()
        };
        let found = spans("acme/widget#1", &context);
        assert!(found[0].1.iter().all(|key| key.contains("acme.ghe.com")));
    }

    #[test]
    fn an_issue_a_pull_request_and_a_stack_are_written_with_a_hash_and_read_back() {
        let context = ReferenceContext {
            hosts: vec![SourceHost {
                kind: KIND.into(),
                host: "acme.ghe.com".into(),
            }],
            containers: vec![Container {
                kind: KIND.into(),
                host: "acme.ghe.com".into(),
                path: "acme/widget".into(),
            }],
            ..ReferenceContext::default()
        };
        for key in [
            ItemKey::issue(KIND, "acme.ghe.com", "acme/widget", 12),
            ItemKey::change(KIND, "acme.ghe.com", "acme/widget", 12),
            ItemKey::stack(KIND, "acme.ghe.com", "acme/widget", 12),
        ] {
            let written = GitHub.reference(&key);
            assert_eq!(written, "acme/widget#12", "{key}");
            let found = GitHub.find_references(&written, &context);
            assert_eq!(found.len(), 1, "{written}");
            assert_eq!(found[0].range, 0..written.len());
            assert!(found[0].candidates.contains(&key), "{key} read back from {written}");
        }
    }
}
