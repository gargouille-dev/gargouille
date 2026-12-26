//! The forges this build knows: the one place of the app that names them.

use std::sync::Arc;

use gargouille_source::SourceKind;

/// Every source kind of this build, for [`Setup::detect`](crate::Setup::detect).
#[must_use]
pub fn source_kinds() -> Vec<Arc<dyn SourceKind>> {
    vec![
        Arc::new(gargouille_github::GitHub),
        Arc::new(gargouille_gitlab::GitLab),
        Arc::new(gargouille_jira::Jira),
    ]
}

#[cfg(test)]
mod tests {
    use gargouille_engine::SourcesConfig;

    use super::*;

    /// Every form an agent writes an item in (#877), read by this build's kinds together: bare
    /// numbers in the home's repository, qualified references, a GitLab project's name then a
    /// merge request, links, and Jira keys of known projects only.
    #[test]
    fn every_form_an_agent_names_an_item_in_is_read_by_its_kind() {
        use gargouille_model::Container;
        use gargouille_model::ItemKey;
        use gargouille_source::{ReferenceContext, SourceHost, find_references};

        let container = |kind: &str, host: &str, path: &str| Container {
            kind: kind.into(),
            host: host.into(),
            path: path.into(),
        };
        let context = ReferenceContext {
            home: Some(ItemKey::change("github", "github.com", "acme/widget", 1).into()),
            hosts: vec![
                SourceHost {
                    kind: "gitlab".into(),
                    host: "gitlab.example.com".into(),
                },
                SourceHost {
                    kind: "jira".into(),
                    host: "issues.example.com".into(),
                },
            ],
            containers: vec![
                container("github", "github.com", "acme/widget"),
                container("gitlab", "gitlab.example.com", "desktop/podman-desktop-mirror"),
                container("jira", "issues.example.com", "RHDESK"),
            ],
        };
        let text = "Merged #290 and acme/gadget#12; desktop/app!87 and podman-desktop-mirror !1501 \
            wait. See https://gitlab.example.com/desktop/app/-/merge_requests/9 and \
            https://issues.example.com/browse/OTHER-3. For RHDESK-1203, not UTF-8 nor CVE-2026-1234.";
        let found: Vec<(&str, String)> = find_references(&source_kinds(), text, &context)
            .into_iter()
            .map(|found| (&text[found.range], found.candidates[0].to_string()))
            .collect();
        assert_eq!(
            found,
            [
                ("#290", "github:github.com/acme/widget#290".to_owned()),
                ("acme/gadget#12", "github:github.com/acme/gadget#12".to_owned()),
                ("desktop/app!87", "gitlab:gitlab.example.com/desktop/app!87".to_owned()),
                (
                    "podman-desktop-mirror !1501",
                    "gitlab:gitlab.example.com/desktop/podman-desktop-mirror!1501".to_owned()
                ),
                (
                    "https://gitlab.example.com/desktop/app/-/merge_requests/9",
                    "gitlab:gitlab.example.com/desktop/app!9".to_owned()
                ),
                (
                    "https://issues.example.com/browse/OTHER-3",
                    "jira:issues.example.com/OTHER-3".to_owned()
                ),
                ("RHDESK-1203", "jira:issues.example.com/RHDESK-1203".to_owned()),
            ]
        );
    }

    #[test]
    fn every_option_a_kind_reads_is_declared() {
        let config = SourcesConfig::parse(
            r#"
version = 1

[[connection]]
id = "github"
kind = "github"
url = "https://github.com"

[[connection]]
id = "jira"
kind = "jira"
url = "https://example.atlassian.net"
email = "me@example.com"

[[feed]]
id = "notifications"
connection = "github"
kind = "notifications"
days = 14

[[feed]]
id = "roadmap"
connection = "github"
kind = "project"
owner = "acme"
number = 7
status_field = "Stage"

[[feed]]
id = "bugs"
connection = "jira"
kind = "jql"
query = "project = ACME"

[[feed]]
id = "mine"
connection = "jira"
kind = "filter"
filter = 10001

[[feed]]
id = "sprint"
connection = "jira"
kind = "board"
board = 42
"#,
        )
        .unwrap();
        assert_eq!(config.unknown_options(&source_kinds()), Vec::<String>::new());
    }

    #[test]
    fn a_known_providers_mark_never_takes_a_sources() {
        // Marks are kept by id, the sources' and the providers' together.
        for known in gargouille_engine::KNOWN {
            assert!(
                source_kinds().iter().all(|kind| kind.identity().id != known.id),
                "{}",
                known.id
            );
        }
    }
}
