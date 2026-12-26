//! GitLab's references in a text: its links, `group/project!34` and `group/project#12`, `!34`
//! and `#12` in the home project, and `project !34`, a known project's name then a merge request
//! (as people and agents write it). Unlike GitHub, the marker tells a merge request (`!`) from an
//! issue (`#`).

use std::sync::LazyLock;

use gargouille_model::ItemKey;
use gargouille_source::{Found, ReferenceContext, SourceKind, linked_items, starts_reference};
use regex::Regex;

use crate::KIND;

static QUALIFIED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([A-Za-z0-9][A-Za-z0-9_.-]*(?:/[A-Za-z0-9][A-Za-z0-9_.-]*)+)([!#])([0-9]+)\b")
        .expect("a valid pattern")
});
/// A project's name, white space, a merge request: `podman-desktop-mirror !1501`, also across a
/// wrapped line (a blank line ends a Markdown paragraph first). Not an issue's `#`: "step #2" is
/// prose far more often than a project named `step`.
static NAMED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z0-9][A-Za-z0-9_.-]*)\s+!([0-9]+)\b").expect("a valid pattern"));
static BARE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([!#])([0-9]+)\b").expect("a valid pattern"));

/// The item `marker` (`!` or `#`) and `number` name in `path` on `host`.
fn key(host: &str, path: &str, marker: &str, number: u64) -> ItemKey {
    if marker == "!" {
        ItemKey::change(KIND, host, path, number)
    } else {
        ItemKey::issue(KIND, host, path, number)
    }
}

pub(crate) fn find(kind: &dyn SourceKind, text: &str, context: &ReferenceContext) -> Vec<Found> {
    let mut found = linked_items(kind, text);
    let hosts = context.hosts_of(KIND, "gitlab.com");
    for capture in QUALIFIED.captures_iter(text) {
        let whole = capture.get(0).expect("the whole match");
        if !starts_reference(text, whole.start()) {
            continue;
        }
        let Ok(number) = capture[3].parse() else { continue };
        let candidates = hosts
            .iter()
            .map(|host| key(host, &capture[1], &capture[2], number))
            .collect();
        found.push(Found {
            range: whole.range(),
            candidates,
        });
    }
    for capture in NAMED.captures_iter(text) {
        let whole = capture.get(0).expect("the whole match");
        if !starts_reference(text, whole.start()) {
            continue;
        }
        let Ok(number) = capture[2].parse() else { continue };
        // The projects known by that name, on any host: the home project first, then those on
        // its host; among the rest, the one Gargouille has is the likeliest.
        let mut candidates: Vec<ItemKey> = context
            .containers
            .iter()
            .filter(|container| {
                container.kind == KIND
                    && container
                        .path
                        .rsplit('/')
                        .next()
                        .is_some_and(|name| name.eq_ignore_ascii_case(&capture[1]))
            })
            .map(|container| ItemKey::change(KIND, &container.host, &container.path, number))
            .collect();
        if let Some(home) = context.home_of(KIND) {
            candidates.sort_by_key(|candidate| {
                (
                    !(candidate.host() == home.host && candidate.path() == home.path),
                    candidate.host() != home.host,
                )
            });
        }
        if !candidates.is_empty() {
            found.push(Found {
                range: whole.range(),
                candidates,
            });
        }
    }
    if let Some(home) = context.home_of(KIND) {
        for capture in BARE.captures_iter(text) {
            let whole = capture.get(0).expect("the whole match");
            if !starts_reference(text, whole.start()) {
                continue;
            }
            let Ok(number) = capture[2].parse() else { continue };
            found.push(Found {
                range: whole.range(),
                candidates: vec![key(&home.host, &home.path, &capture[1], number)],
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
    use crate::GitLab;

    fn spans(text: &str, context: &ReferenceContext) -> Vec<(String, Vec<String>)> {
        find(&GitLab, text, context)
            .into_iter()
            .map(|found| {
                (
                    text[found.range].to_owned(),
                    found.candidates.iter().map(ToString::to_string).collect(),
                )
            })
            .collect()
    }

    fn context() -> ReferenceContext {
        ReferenceContext {
            home: Some(ItemKey::change(KIND, "gitlab.acme.com", "group/app", 88).into()),
            hosts: vec![SourceHost {
                kind: KIND.into(),
                host: "gitlab.acme.com".into(),
            }],
            ..ReferenceContext::default()
        }
    }

    #[test]
    fn a_link_to_a_self_hosted_instance_is_one_item() {
        let found = spans(
            "see https://gitlab.acme.com/group/sub/app/-/merge_requests/9",
            &ReferenceContext::default(),
        );
        assert_eq!(found[0].1, ["gitlab:gitlab.acme.com/group/sub/app!9"]);
    }

    #[test]
    fn the_marker_tells_a_merge_request_from_an_issue() {
        let found = spans("group/app!34 and group/sub/app#12", &context());
        assert_eq!(found[0].1, ["gitlab:gitlab.acme.com/group/app!34"]);
        assert_eq!(found[1].1, ["gitlab:gitlab.acme.com/group/sub/app#12"]);
    }

    #[test]
    fn bare_references_are_read_in_the_home_project_only() {
        assert_eq!(spans("needs !103", &ReferenceContext::default()), []);
        let found = spans("needs !103, fixes #7", &context());
        assert_eq!(found[0].1, ["gitlab:gitlab.acme.com/group/app!103"]);
        assert_eq!(found[1].1, ["gitlab:gitlab.acme.com/group/app#7"]);
    }

    /// The projects `group/podman-desktop-mirror` and `other/podman-desktop-mirror` known on
    /// `gitlab.acme.com`, `group/app` on `gitlab.example.com`.
    fn known() -> ReferenceContext {
        let container = |host: &str, path: &str| Container {
            kind: KIND.into(),
            host: host.into(),
            path: path.into(),
        };
        ReferenceContext {
            containers: vec![
                container("gitlab.acme.com", "group/podman-desktop-mirror"),
                container("gitlab.acme.com", "other/podman-desktop-mirror"),
                container("gitlab.example.com", "group/app"),
                Container {
                    kind: "github".into(),
                    ..container("github.com", "acme/widget")
                },
            ],
            ..ReferenceContext::default()
        }
    }

    #[test]
    fn a_known_projects_name_then_a_merge_request_is_that_merge_request() {
        let found = spans("needs podman-desktop-mirror !1501 and App !7.", &known());
        assert_eq!(
            found,
            [
                (
                    "podman-desktop-mirror !1501".to_owned(),
                    vec![
                        "gitlab:gitlab.acme.com/group/podman-desktop-mirror!1501".to_owned(),
                        "gitlab:gitlab.acme.com/other/podman-desktop-mirror!1501".to_owned(),
                    ]
                ),
                (
                    "App !7".to_owned(),
                    vec!["gitlab:gitlab.example.com/group/app!7".to_owned()]
                ),
            ]
        );
    }

    #[test]
    fn the_home_project_is_the_likeliest_of_those_sharing_its_name() {
        let mut context = known();
        context.home = Some(ItemKey::change(KIND, "gitlab.acme.com", "other/podman-desktop-mirror", 1499).into());
        let found = spans("podman-desktop-mirror !1501", &context);
        assert_eq!(
            found[0].1,
            [
                "gitlab:gitlab.acme.com/other/podman-desktop-mirror!1501",
                "gitlab:gitlab.acme.com/group/podman-desktop-mirror!1501",
            ]
        );
    }

    #[test]
    fn a_project_on_the_homes_host_is_likelier_than_one_elsewhere() {
        let mut context = known();
        context.containers.push(Container {
            kind: KIND.into(),
            host: "gitlab.example.com".into(),
            path: "fork/podman-desktop-mirror".into(),
        });
        context.home = Some(ItemKey::change(KIND, "gitlab.example.com", "group/app", 1).into());
        let found = spans("podman-desktop-mirror !1501", &context);
        assert_eq!(
            found[0].1,
            [
                "gitlab:gitlab.example.com/fork/podman-desktop-mirror!1501",
                "gitlab:gitlab.acme.com/group/podman-desktop-mirror!1501",
                "gitlab:gitlab.acme.com/other/podman-desktop-mirror!1501",
            ]
        );
    }

    #[test]
    fn a_name_and_its_merge_request_may_be_split_by_a_wrapped_line_or_more_spaces() {
        for text in ["podman-desktop-mirror\n!1501", "podman-desktop-mirror  !1501"] {
            let found = spans(text, &known());
            assert_eq!(found.len(), 1, "{text:?}");
            assert_eq!(found[0].0, text);
        }
    }

    #[test]
    fn a_wrapped_name_wins_over_a_bare_reference_in_another_home() {
        let mut context = known();
        context.home = Some(ItemKey::change(KIND, "gitlab.example.com", "group/app", 1).into());
        let kinds: [std::sync::Arc<dyn SourceKind>; 1] = [std::sync::Arc::new(GitLab)];
        let found = gargouille_source::find_references(&kinds, "see podman-desktop-mirror\n!1501", &context);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].candidates[0].to_string(),
            "gitlab:gitlab.acme.com/group/podman-desktop-mirror!1501"
        );
    }

    #[test]
    fn a_name_no_gitlab_project_has_is_not_a_reference() {
        assert_eq!(spans("see widget !3, or prose !4", &known()), []);
        assert_eq!(
            spans("podman-desktop-mirror !1501", &ReferenceContext::default()),
            [],
            "no project known"
        );
    }

    #[test]
    fn a_name_then_an_issue_number_is_not_read_as_the_projects_issue() {
        // "step #2", "app #3": too common in prose for a name to make a number an issue.
        assert_eq!(spans("app #3", &known()), []);
    }

    #[test]
    fn a_name_inside_a_path_is_not_a_projects_name() {
        assert_eq!(spans("acme/app !7", &known()), []);
    }

    #[test]
    fn an_exclamation_after_a_word_is_not_a_reference() {
        assert_eq!(spans("wow!3", &context()), []);
    }

    #[test]
    fn an_issue_is_written_with_a_hash_a_merge_request_with_a_bang_and_read_back() {
        let context = ReferenceContext {
            hosts: vec![SourceHost {
                kind: KIND.into(),
                host: "gitlab.acme.com".into(),
            }],
            containers: vec![Container {
                kind: KIND.into(),
                host: "gitlab.acme.com".into(),
                path: "group/sub/app".into(),
            }],
            ..ReferenceContext::default()
        };
        for (key, expected) in [
            (
                ItemKey::issue(KIND, "gitlab.acme.com", "group/sub/app", 12),
                "group/sub/app#12",
            ),
            (
                ItemKey::change(KIND, "gitlab.acme.com", "group/sub/app", 34),
                "group/sub/app!34",
            ),
        ] {
            let written = GitLab.reference(&key);
            assert_eq!(written, expected, "{key}");
            let found = GitLab.find_references(&written, &context);
            assert_eq!(found.len(), 1, "{written}");
            assert_eq!(found[0].range, 0..written.len());
            assert_eq!(
                found[0].candidates,
                std::slice::from_ref(&key),
                "{key} read back from {written}"
            );
        }
    }
}
