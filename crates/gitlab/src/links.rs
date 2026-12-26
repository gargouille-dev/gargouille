//! GitLab's links: `https://<host>/<group>/<project>/-/merge_requests/<iid>` and `…/-/issues/<iid>`,
//! and what follows the number: a page (`/diffs`, `/commits`) and a place on it (`#note_…`, a
//! file).

use std::sync::LazyLock;

use gargouille_model::{ItemKey, ItemLink, ItemRef, LinkTarget, is_commit_id};
use gargouille_source::{LinkTail, hex, number_id};
use regex::Regex;
use sha1::{Digest as _, Sha1};

use crate::{KIND, MAX_DEPTH};

/// A file of the changes, maybe a line of it (`_<old>_<new>`).
static FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9a-f]{40})(?:_[0-9]+_[0-9]+)?$").expect("a valid pattern"));

/// The item `text` links to, and what it points at there. The `/-/` is GitLab's own, so a
/// self-hosted instance's links are recognised too.
pub(crate) fn parse(text: &str) -> Option<ItemLink> {
    let url = text.trim();
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    let (project, item) = path.split_once("/-/")?;
    let (kind, rest) = item.split_once(['/', '#', '?'])?;
    let (iid, tail) = LinkTail::after_segment(rest);
    let iid = iid.parse().ok()?;
    let host = host.to_ascii_lowercase();
    if !gargouille_source::is_safe_path(project, 2..=MAX_DEPTH) {
        return None;
    }
    let (key, target) = match kind {
        "merge_requests" => (
            ItemKey::change(KIND, &host, project, iid),
            note(&tail).or_else(|| in_merge_request(&tail)),
        ),
        "issues" => (ItemKey::issue(KIND, &host, project, iid), note(&tail)),
        _ => return None,
    };
    Some(ItemLink {
        key,
        target,
        url: url.to_owned(),
    })
}

/// The anchor of the file at `path`.
pub(crate) fn file_anchor(path: &str) -> String {
    hex(&Sha1::digest(path.as_bytes()))
}

/// The note `tail` points at. Notes on the code are numbered with the others and linked to the
/// same way, so a link never tells which it is: a comment, whatever its page ([`may_be_on_code`]).
fn note(tail: &LinkTail) -> Option<LinkTarget> {
    let id = tail.fragment().strip_prefix("note_")?;
    number_id(id).map(LinkTarget::Comment)
}

/// Whether `link` is to a note of a merge request: one on the code or not. An issue has no code.
pub(crate) fn may_be_on_code(link: &ItemLink) -> bool {
    matches!(link.target, Some(LinkTarget::Comment(_))) && matches!(link.key.item(), ItemRef::Change(_))
}

/// The page of a merge request `tail` is, or the file it points at there.
fn in_merge_request(tail: &LinkTail) -> Option<LinkTarget> {
    match tail.segments()[..] {
        ["diffs"] => {
            if let Some(file) = FILE.captures(tail.fragment()) {
                return Some(LinkTarget::File(file[1].to_owned()));
            }
            let commit = tail.parameter("commit_id").filter(|sha| is_commit_id(sha));
            Some(commit.map_or(LinkTarget::Files, |sha| LinkTarget::Commit(sha.to_ascii_lowercase())))
        }
        ["commits"] => Some(LinkTarget::Commits),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: &str = "https://gitlab.example.com/acme/tools/cli/-/merge_requests/12";
    const ISSUE: &str = "https://gitlab.example.com/acme/tools/cli/-/issues/7";
    const SHA: &str = "809ed391ac23c075a5859476c0593c63feeb0bca";

    /// What `url` points at in the item it must still be a link to.
    fn target(url: &str) -> Option<LinkTarget> {
        let link = parse(url).unwrap_or_else(|| panic!("no link: {url}"));
        let (host, project) = ("gitlab.example.com", "acme/tools/cli");
        let key = if url.contains("/issues/") {
            ItemKey::issue(KIND, host, project, 7)
        } else {
            ItemKey::change(KIND, host, project, 12)
        };
        assert_eq!(link.key, key, "{url}");
        assert_eq!(link.url, url, "as written");
        link.target
    }

    #[test]
    fn an_item_alone_has_no_target() {
        for tail in ["", "/", "?tab=x", "#", "/pipelines", "/designs"] {
            assert_eq!(target(&format!("{REQUEST}{tail}")), None, "{tail}");
            assert_eq!(target(&format!("{ISSUE}{tail}")), None, "{tail}");
        }
    }

    #[test]
    fn a_note_is_a_comment_on_any_page() {
        let note = Some(LinkTarget::Comment("2331".into()));
        for tail in ["", "/", "?a=1", "/diffs", "/diffs/?commit_id=809ed39", "/commits"] {
            assert_eq!(target(&format!("{REQUEST}{tail}#note_2331")), note, "{tail}");
        }
        assert_eq!(target(&format!("{ISSUE}#note_2331")), note);
        assert_eq!(target(&format!("{ISSUE}/?a=1#note_2331")), note);
    }

    #[test]
    fn only_a_merge_requests_notes_may_be_on_the_code() {
        let may = |url: &str| may_be_on_code(&parse(url).unwrap());
        for tail in ["#note_2331", "/diffs#note_2331"] {
            assert!(may(&format!("{REQUEST}{tail}")), "{tail}");
        }
        assert!(!may(&format!("{ISSUE}#note_2331")), "an issue has no code");
        for tail in ["", "/diffs", "/commits", "/diffs?commit_id=809ed39"] {
            assert!(!may(&format!("{REQUEST}{tail}")), "{tail}: no comment");
        }
    }

    #[test]
    fn the_files_and_the_commits_are_pages() {
        for tail in [
            "/diffs",
            "/diffs/",
            "/diffs?view=parallel&w=1",
            "/diffs?commit_id=main",
            "/diffs#x",
        ] {
            assert_eq!(target(&format!("{REQUEST}{tail}")), Some(LinkTarget::Files), "{tail}");
        }
        assert_eq!(target(&format!("{REQUEST}/commits/")), Some(LinkTarget::Commits));
    }

    #[test]
    fn a_commit_is_in_the_query() {
        for tail in ["/diffs?commit_id=", "/diffs/?view=inline&commit_id="] {
            assert_eq!(
                target(&format!("{REQUEST}{tail}{SHA}&w=1")),
                Some(LinkTarget::Commit(SHA.into())),
                "{tail}"
            );
        }
        assert_eq!(
            target(&format!("{REQUEST}/diffs?commit_id=809ED39")),
            Some(LinkTarget::Commit("809ed39".into()))
        );
    }

    #[test]
    fn a_file_is_named_with_or_without_a_line() {
        let anchor = file_anchor("src/lib.rs");
        for page in ["/diffs", "/diffs/", "/diffs?view=parallel", "/diffs?commit_id=809ed39"] {
            for line in ["", "_10_12", "_0_1"] {
                let tail = format!("{page}#{anchor}{line}");
                assert_eq!(
                    target(&format!("{REQUEST}{tail}")),
                    Some(LinkTarget::File(anchor.clone())),
                    "{tail}"
                );
            }
        }
        for fragment in [
            &anchor[1..],
            &format!("{anchor}0"),
            &format!("{anchor}_1"),
            &format!("{anchor}_1_x"),
        ] {
            assert_eq!(
                target(&format!("{REQUEST}/diffs#{fragment}")),
                Some(LinkTarget::Files),
                "{fragment}"
            );
        }
        assert_eq!(target(&format!("{REQUEST}#{anchor}")), None, "not the diffs");
    }

    #[test]
    fn what_does_not_fit_is_no_target() {
        for tail in [
            "#note_",
            "#note_1a",
            "#note_-1",
            "#note_007",
            "/diffs/x",
            "/commits/809ed39",
            "//diffs",
        ] {
            assert_eq!(target(&format!("{REQUEST}{tail}")), None, "{tail}");
        }
        for tail in ["/diffs", "/commits", "#note_x"] {
            assert_eq!(target(&format!("{ISSUE}{tail}")), None, "{tail}");
        }
    }

    #[test]
    fn a_files_anchor_is_its_paths_sha1() {
        // `printf README.md | sha1sum`
        assert_eq!(file_anchor("README.md"), "8ec9a00bfd09b3190ac6b22251dbb1aa95a0579d");
    }

    #[test]
    fn the_url_is_kept_as_written_but_the_space_around_it() {
        let url = "https://GitLab.com/acme/app/-/merge_requests/3/diffs/?a=%2F&b=_*x*_#note_5";
        let link = parse(&format!(" {url}\n")).unwrap();
        assert_eq!(link.url, url);
        assert_eq!(link.key, ItemKey::change(KIND, "gitlab.com", "acme/app", 3));
        assert_eq!(link.target, Some(LinkTarget::Comment("5".into())));
    }
}
