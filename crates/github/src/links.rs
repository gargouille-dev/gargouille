//! GitHub's links: `https://<host>/<owner>/<repo>/pull/<n>`, `…/issues/<n>` and `…/stack/<n>`, and what follows
//! the number: a page (`/files`, that GitHub now also names `/changes`, `/commits`, one commit)
//! and a place on it (`#issuecomment-…`, `#discussion_r…`, `#diff-…`).

use std::sync::LazyLock;

use gargouille_model::{ItemKey, ItemLink, LinkTarget, is_commit_id};
use gargouille_source::{LinkTail, hex, number_id};
use regex::Regex;
use sha2::{Digest as _, Sha256};

use crate::{KIND, details, is_github_host};

/// A file of the changes, maybe a line of it or several (`R10`, `L4-R20`).
static FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^diff-([0-9a-f]{64})(?:[LR][0-9]+(?:-[LR][0-9]+)?)?$").expect("a valid pattern"));

/// The item `text` links to, and what it points at there.
///
/// Only hosts that are GitHub whatever the configuration: github.com and GitHub Enterprise Cloud
/// (`*.ghe.com`). A GitLab or Gitea link has the same shape and is not ours.
pub(crate) fn parse(text: &str) -> Option<ItemLink> {
    let url = text.trim();
    let mut rest = url.strip_prefix("https://")?;
    let mut next = || {
        let (part, after) = rest.split_once(['/', '#', '?'])?;
        rest = after;
        Some(part)
    };
    let (host, owner, repo, kind) = (next()?, next()?, next()?, next()?);
    let (number, tail) = LinkTail::after_segment(rest);
    let host = host.to_ascii_lowercase();
    let path = format!("{owner}/{repo}");
    if !is_github_host(&host) || !gargouille_source::is_safe_path(&path, 2..=2) {
        return None;
    }
    let number = number.parse().ok()?;
    let (key, target) = match kind {
        "pull" => (ItemKey::change(KIND, &host, &path, number), in_pull_request(&tail)),
        "issues" => (ItemKey::issue(KIND, &host, &path, number), comment(&tail)),
        "stack" => (ItemKey::stack(KIND, &host, &path, number), None),
        _ => return None,
    };
    Some(ItemLink {
        key,
        target,
        url: url.to_owned(),
    })
}

/// The anchor of the file at `path`: what follows `#diff-`.
pub(crate) fn file_anchor(path: &str) -> String {
    hex(&Sha256::digest(path.as_bytes()))
}

/// The comment of the conversation `tail` points at.
fn comment(tail: &LinkTail) -> Option<LinkTarget> {
    let id = tail.fragment().strip_prefix("issuecomment-")?;
    number_id(id).map(LinkTarget::Comment)
}

/// What `tail` points at in a pull request: the place its fragment names, else its page.
fn in_pull_request(tail: &LinkTail) -> Option<LinkTarget> {
    let segments = tail.segments();
    let fragment = tail.fragment();
    let (page, place) = match segments[..] {
        ["files" | "changes"] => (Some(LinkTarget::Files), in_files(fragment)),
        // Several commits are not one: the files they change.
        ["files" | "changes", range] if is_range(range) => (Some(LinkTarget::Files), in_files(fragment)),
        ["files" | "changes", sha] if is_commit_id(sha) => (commit(sha), in_files(fragment)),
        ["commits"] => (Some(LinkTarget::Commits), None),
        // `#r12` there may be a comment on the commit, which is not in the review.
        ["commits", sha] if is_commit_id(sha) => (commit(sha), file(fragment)),
        _ => (None, None),
    };
    comment(tail).or_else(|| in_review(fragment)).or(place).or(page)
}

/// The review, or the comment on the code, `fragment` names on any page.
fn in_review(fragment: &str) -> Option<LinkTarget> {
    if let Some(id) = fragment.strip_prefix("discussion_r") {
        return number_id(id).map(LinkTarget::CodeComment);
    }
    let id = number_id(fragment.strip_prefix("pullrequestreview-")?)?;
    Some(LinkTarget::Review(details::review_id(&id)))
}

/// What `fragment` names on a page of files: a file, or a comment on the code (`#r12`, the same
/// number as `#discussion_r12`; elsewhere it may be a comment on a commit).
fn in_files(fragment: &str) -> Option<LinkTarget> {
    file(fragment).or_else(|| number_id(fragment.strip_prefix('r')?).map(LinkTarget::CodeComment))
}

/// The file `fragment` names on a page showing the files of a change or of a commit.
fn file(fragment: &str) -> Option<LinkTarget> {
    Some(LinkTarget::File(FILE.captures(fragment)?[1].to_owned()))
}

fn commit(sha: &str) -> Option<LinkTarget> {
    is_commit_id(sha).then(|| LinkTarget::Commit(sha.to_ascii_lowercase()))
}

/// Whether `text` is a range of commits: `<sha>..<sha>`, or from the `BASE` or to the `HEAD`.
fn is_range(text: &str) -> bool {
    text.split_once("..")
        .is_some_and(|(from, to)| (from == "BASE" || is_commit_id(from)) && (to == "HEAD" || is_commit_id(to)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PULL: &str = "https://github.com/acme/widget/pull/12";
    const ISSUE: &str = "https://github.com/acme/widget/issues/7";
    const SHA: &str = "809ed391ac23c075a5859476c0593c63feeb0bca";
    /// `src/lib.rs`'s.
    const ANCHOR: &str = "b1a35a68f14e696205874893c07fd24fdb88882b47c23cc0e0c80a30c7d53759";

    /// What `url` points at in the item it must still be a link to.
    fn target(url: &str) -> Option<LinkTarget> {
        let link = parse(url).unwrap_or_else(|| panic!("no link: {url}"));
        let key = if url.contains("/issues/") {
            ItemKey::issue(KIND, "github.com", "acme/widget", 7)
        } else {
            ItemKey::change(KIND, "github.com", "acme/widget", 12)
        };
        assert_eq!(link.key, key, "{url}");
        assert_eq!(link.url, url, "as written");
        link.target
    }

    fn comment(id: &str) -> LinkTarget {
        LinkTarget::Comment(id.into())
    }

    fn code_comment(id: &str) -> LinkTarget {
        LinkTarget::CodeComment(id.into())
    }

    fn file() -> LinkTarget {
        LinkTarget::File(ANCHOR.into())
    }

    #[test]
    fn an_item_alone_has_no_target() {
        for tail in ["", "/", "?w=1", "#", "#issue-12", "/checks", "/checks?check_run_id=1"] {
            assert_eq!(target(&format!("{PULL}{tail}")), None, "{tail}");
            assert_eq!(target(&format!("{ISSUE}{tail}")), None, "{tail}");
        }
    }

    #[test]
    fn a_stack_is_an_item_whatever_follows_its_number() {
        for tail in ["", "/", "?w=1", "#issuecomment-1"] {
            let url = format!("https://github.com/acme/widget/stack/56{tail}");
            let link = parse(&url).unwrap_or_else(|| panic!("no link: {url}"));
            assert_eq!(link.key, ItemKey::stack(KIND, "github.com", "acme/widget", 56), "{url}");
            assert_eq!((link.target, link.url), (None, url));
        }
        assert_eq!(parse("https://github.com/acme/widget/stack/new"), None);
        assert_eq!(parse("https://gitlab.com/acme/widget/stack/56"), None);
    }

    #[test]
    fn a_comment_is_named_on_an_issue_and_a_pull_request() {
        for tail in ["", "/", "?w=1", "/?w=1&b=/files"] {
            let tail = format!("{tail}#issuecomment-8011390040");
            assert_eq!(target(&format!("{PULL}{tail}")), Some(comment("8011390040")), "{tail}");
            assert_eq!(target(&format!("{ISSUE}{tail}")), Some(comment("8011390040")), "{tail}");
        }
    }

    #[test]
    fn a_comment_on_the_code_is_named_on_any_page_of_a_pull_request() {
        for page in ["", "/files", "/changes/", "/files?w=1", &format!("/changes/{SHA}")] {
            assert_eq!(
                target(&format!("{PULL}{page}#discussion_r5016078994")),
                Some(code_comment("5016078994")),
                "{page}"
            );
        }
    }

    #[test]
    fn the_files_pages_shorter_name_for_a_code_comment_is_read_there_only() {
        assert_eq!(
            target(&format!("{PULL}/files#r99538549")),
            Some(code_comment("99538549"))
        );
        assert_eq!(
            target(&format!("{PULL}/changes/{SHA}#r99538549")),
            Some(code_comment("99538549"))
        );
        assert_eq!(target(&format!("{PULL}#r99538549")), None);
        assert_eq!(
            target(&format!("{PULL}/commits/{SHA}#r99538549")),
            Some(LinkTarget::Commit(SHA.into())),
            "maybe a comment on the commit"
        );
    }

    #[test]
    fn a_review_has_the_id_its_entry_in_the_conversation_has() {
        assert_eq!(
            target(&format!("{PULL}#pullrequestreview-31")),
            Some(LinkTarget::Review("review-31".into()))
        );
    }

    #[test]
    fn the_files_have_two_names() {
        for tail in [
            "/files",
            "/files/",
            "/changes",
            "/changes/?diff=split&w=1",
            "/files#diff",
        ] {
            assert_eq!(target(&format!("{PULL}{tail}")), Some(LinkTarget::Files), "{tail}");
        }
    }

    #[test]
    fn a_file_is_named_with_or_without_lines() {
        for page in [
            "/files",
            "/changes/",
            "/changes?diff=split",
            &format!("/files/{SHA}"),
            &format!("/commits/{SHA}"),
            &format!("/commits/{SHA}/?diff=split"),
        ] {
            for lines in ["", "R10", "L4", "R10-R20", "L4-R20"] {
                let tail = format!("{page}#diff-{ANCHOR}{lines}");
                assert_eq!(target(&format!("{PULL}{tail}")), Some(file()), "{tail}");
            }
        }
    }

    #[test]
    fn what_is_no_file_of_a_page_of_files_is_that_page() {
        for fragment in [
            "diff-",
            "diff-abc",
            &format!("diff-{}", &ANCHOR[1..]),
            &format!("diff-{ANCHOR}0"),
            &format!("diff-{ANCHOR}R"),
            &format!("diff-{ANCHOR}R1/../x"),
            &format!("diff-{ANCHOR}\n"),
            &format!("diff-{}", "é".repeat(64)),
        ] {
            assert_eq!(
                parse(&format!("{PULL}/files#{fragment}x")).unwrap().target,
                Some(LinkTarget::Files)
            );
        }
        assert_eq!(target(&format!("{PULL}#diff-{ANCHOR}")), None, "not a page of files");
        assert_eq!(target(&format!("{PULL}/commits/main#diff-{ANCHOR}")), None, "no commit");
        assert_eq!(
            target(&format!("{PULL}/commits#diff-{ANCHOR}")),
            Some(LinkTarget::Commits),
            "it lists commits, no file"
        );
    }

    #[test]
    fn a_commit_is_named_on_three_pages() {
        for page in ["commits", "files", "changes"] {
            for sha in [SHA, "809ED39"] {
                assert_eq!(
                    target(&format!("{PULL}/{page}/{sha}/")),
                    Some(LinkTarget::Commit(sha.to_lowercase())),
                    "{page}"
                );
            }
        }
        assert_eq!(target(&format!("{PULL}/commits")), Some(LinkTarget::Commits));
        assert_eq!(target(&format!("{PULL}/commits/")), Some(LinkTarget::Commits));
    }

    #[test]
    fn a_range_of_commits_is_the_files_it_changes_not_one_commit() {
        for range in [
            format!("{SHA}..809ed39"),
            format!("BASE..{SHA}"),
            format!("{SHA}..HEAD"),
        ] {
            assert_eq!(
                target(&format!("{PULL}/files/{range}")),
                Some(LinkTarget::Files),
                "{range}"
            );
            assert_eq!(
                target(&format!("{PULL}/changes/{range}#diff-{ANCHOR}")),
                Some(file()),
                "{range}"
            );
        }
    }

    #[test]
    fn what_does_not_fit_is_no_target() {
        for tail in [
            "#issuecomment-",
            "#issuecomment-1a",
            "#issuecomment-007",
            "#issuecomment-+1",
            "#issuecomment-1#x",
            "#discussion_r",
            "#discussion_r-1",
            "#pullrequestreview-x",
            "/commits/main",
            "/commits/..",
            "/files/809ed39..",
            "/files/809ed39..main",
            "/files/809ed39...809ed40",
            "/files/main",
            "/files/main#r12",
            "/files/809ed39/x",
            "/Files",
            "//files",
            "?x=/files",
            "?x=#files",
        ] {
            assert_eq!(target(&format!("{PULL}{tail}")), None, "{tail}");
        }
    }

    #[test]
    fn an_issue_has_no_review_no_files_and_no_commits() {
        for tail in [
            "#discussion_r1",
            "#pullrequestreview-1",
            "/files",
            "/files#r1",
            "/commits",
        ] {
            assert_eq!(target(&format!("{ISSUE}{tail}")), None, "{tail}");
        }
    }

    #[test]
    fn a_files_anchor_is_the_one_its_link_has() {
        // From https://github.com/gargouille-dev/gargouille/pull/1072/changes
        let anchor = "ee9a522875130ee90f582125b5d502af3618bac9fadcba47adec9d15be247914";
        assert_eq!(file_anchor("crates/gargouille/src/item/mod.rs"), anchor);
        assert_eq!(
            parse(&format!("{PULL}/changes#diff-{anchor}")).unwrap().target,
            Some(LinkTarget::File(file_anchor("crates/gargouille/src/item/mod.rs")))
        );
    }

    #[test]
    fn the_url_is_kept_as_written_but_the_space_around_it() {
        let url = "https://GitHub.com/acme/widget/pull/12/files/?a=%2F&b=_*x*_#issuecomment-5";
        let link = parse(&format!(" {url}\n")).unwrap();
        assert_eq!(link.url, url);
        assert_eq!(link.key.host(), "github.com");
        assert_eq!(link.target, Some(comment("5")));
    }
}
