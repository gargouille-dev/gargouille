//! Where the bare references (`#12`, `!45`) of a session are read: its home, the one repository
//! it was started with (#1012). With several there is no telling which one a bare number means:
//! it has none, and only the full form (`owner/repo#12`) names an item.
//!
//! What it was started with never changes: an item linked to it later, or to its items on the
//! forge, leaves its home as it is, so what its texts name stays the same.

use std::collections::HashMap;

use gargouille_model::agent::{SessionAbout, SessionKey};
use gargouille_model::{Container, ItemKey, ItemRef};
use gargouille_source::SourceHost;
use gargouille_store::Reader;

/// Each connection's kind and host, by its id: where its repositories are.
pub(crate) type Hosts = HashMap<String, SourceHost>;

/// `repository` of `connection`, where it is; `None` for a connection there no longer is.
pub(crate) fn repository(hosts: &Hosts, connection: &str, repository: &str) -> Option<Container> {
    let host = hosts.get(connection)?;
    Some(Container {
        kind: host.kind.clone(),
        host: host.host.clone(),
        path: repository.to_owned(),
    })
}

/// The one repository `items` and `works_in` are in; `None` for none, or several. A ticket is in
/// no repository.
pub(crate) fn only<'a>(items: impl IntoIterator<Item = &'a ItemKey>, works_in: Option<Container>) -> Option<Container> {
    let mut repositories = items
        .into_iter()
        .filter(|item| !matches!(item.item(), ItemRef::Ticket(_)))
        .map(Container::from)
        .chain(works_in);
    let first = repositories.next()?;
    repositories.all(|other| other.is(&first)).then_some(first)
}

/// Session `key`'s home, as stored: of its item, the items it was started with and the repository
/// it works in. A sub-agent's is that of the session it works for.
pub(crate) fn read_in(r: &Reader<'_>, key: SessionKey, hosts: &Hosts) -> gargouille_store::Result<Option<Container>> {
    let mut key = key;
    let session = loop {
        let Some(session) = r.session(key)? else {
            return Ok(None);
        };
        match session.parent {
            Some(parent) => key = parent,
            None => break session,
        }
    };
    let mut items = r.started_with(key)?;
    items.extend(session.about.map(|SessionAbout::Item(item)| item));
    let works_in = r
        .session_worktree(key)?
        .and_then(|worktree| repository(hosts, &worktree.connection, &worktree.repository));
    Ok(only(&items, works_in))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(path: &str) -> ItemKey {
        ItemKey::issue("github", "github.com", path, 1)
    }

    #[test]
    fn a_home_is_the_only_repository_there_is() {
        let widget = || Container::from(issue("acme/widget"));
        let ticket = ItemKey::ticket("jira", "issues.example.com", "KEY-1");
        assert_eq!(only(&[], None), None, "none");
        assert_eq!(only(&[], Some(widget())), Some(widget()), "the one it works in");
        assert_eq!(only(&[issue("acme/widget")], None), Some(widget()), "its item's");
        assert_eq!(
            only(
                &[issue("acme/widget"), issue("acme/widget")],
                Some(issue("Acme/Widget").into())
            ),
            Some(widget()),
            "the same, however written"
        );
        assert_eq!(only(std::slice::from_ref(&ticket), None), None, "a ticket is in none");
        assert_eq!(only(&[ticket], Some(widget())), Some(widget()), "nor counts as one");
    }

    #[test]
    fn several_repositories_are_no_home() {
        assert_eq!(only(&[issue("acme/widget"), issue("acme/gadget")], None), None);
        assert_eq!(only(&[issue("acme/widget")], Some(issue("acme/gadget").into())), None);
        let elsewhere = ItemKey::issue("gitlab", "gitlab.com", "acme/widget", 1);
        assert_eq!(only(&[issue("acme/widget"), elsewhere], None), None, "on another forge");
    }
}
