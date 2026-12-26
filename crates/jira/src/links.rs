//! Jira's links: `https://<site>/browse/<KEY-123>`, and the comment they may point at
//! (`?focusedCommentId=…`).

use gargouille_model::{ItemKey, ItemLink, LinkTarget};
use gargouille_source::{LinkTail, number_id};

use crate::{KIND, is_key};

/// The ticket `text` links to, and what it points at there.
pub(crate) fn parse(text: &str) -> Option<ItemLink> {
    let url = text.trim();
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    let (_, ticket) = path.split_once("browse/")?;
    let (key, tail) = LinkTail::after_segment(ticket);
    is_key(key).then(|| ItemLink {
        key: ItemKey::ticket(KIND, &host.to_ascii_lowercase(), key),
        target: comment(&tail).map(LinkTarget::Comment),
        url: url.to_owned(),
    })
}

/// The id of the comment `tail` points at: in its query, or in its fragment (`#comment-…`).
fn comment(tail: &LinkTail) -> Option<String> {
    let named = |name| tail.parameter(name).and_then(number_id);
    // `focusedId` also names an entry of the work log, on its own panel.
    let on_worklog = tail.fragment().starts_with("worklog-")
        || tail
            .parameter("page")
            .is_some_and(|panel| panel.ends_with("worklog-tabpanel"));
    named("focusedCommentId")
        .or_else(|| named("focusedId").filter(|_| !on_worklog))
        .or_else(|| tail.fragment().strip_prefix("comment-").and_then(number_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKET: &str = "https://issues.example.com/browse/OCPBUGS-123";
    const PANELS: &str = "page=com.atlassian.jira.plugin.system.issuetabpanels";

    /// What `url` points at in the ticket it must still be a link to.
    fn target(url: &str) -> Option<LinkTarget> {
        let link = parse(url).unwrap_or_else(|| panic!("no link: {url}"));
        assert_eq!(link.key, ItemKey::ticket(KIND, "issues.example.com", "OCPBUGS-123"));
        assert_eq!(link.url, url, "as written");
        link.target
    }

    #[test]
    fn a_comment_is_in_the_query_or_the_fragment() {
        for tail in [
            "?focusedCommentId=10001",
            "/?focusedCommentId=10001",
            "?focusedId=10001",
            "?a=1&focusedCommentId=10001&b=2",
            "?focusedCommentId=10001#comment-10001",
            "#comment-10001",
            &format!("?focusedCommentId=10001&{PANELS}%3Acomment-tabpanel#comment-10001"),
            &format!("?focusedId=10001&{PANELS}:comment-tabpanel#comment-10001"),
        ] {
            assert_eq!(
                target(&format!("{TICKET}{tail}")),
                Some(LinkTarget::Comment("10001".into())),
                "{tail}"
            );
        }
    }

    #[test]
    fn anything_else_is_no_target() {
        for tail in [
            "",
            "/",
            "?filter=12",
            "?focusedCommentId=",
            "?focusedCommentId=x",
            "?focusedCommentId=1%20",
            "?focusedCommentId",
            "?focusedcommentid=1",
            "?notfocusedCommentId=1",
            "#focusedCommentId=1",
            "#comment-x",
            "?focusedWorklogId=5",
            "?focusedId=5#worklog-5",
            &format!("?focusedId=5&{PANELS}%3Aworklog-tabpanel"),
        ] {
            assert_eq!(target(&format!("{TICKET}{tail}")), None, "{tail}");
        }
    }

    #[test]
    fn the_url_is_kept_as_written_but_the_space_around_it() {
        let url = "https://Issues.Example.com/jira/browse/KEY-1/?a=%2F&b=_*x*_&focusedCommentId=5";
        let link = parse(&format!(" {url}\n")).unwrap();
        assert_eq!(link.url, url);
        assert_eq!(link.key, ItemKey::ticket(KIND, "issues.example.com", "KEY-1"));
        assert_eq!(link.target, Some(LinkTarget::Comment("5".into())));
    }
}
