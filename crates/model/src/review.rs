//! A pull or merge request's changes, as its review shows them: the commits, the files and
//! their patches, the review threads on their lines; and the line comments the user is writing,
//! kept here until the review is submitted.

use serde::{Deserialize, Serialize};

use crate::{Comment, ItemKey, Side, Timestamp};

/// Which of a change's commits a review covers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "range", rename_all = "snake_case")]
pub enum ChangeRange {
    /// All of them: the change as it would merge, from where it leaves its base.
    All,
    /// From commit `first` to commit `last`, both included (one commit: the same twice), in
    /// the change's order (oldest first).
    Commits {
        /// The first commit, its full id.
        first: String,
        /// The last commit, its full id.
        last: String,
    },
}

/// A change's changes, over a [`ChangeRange`]: what a review shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    /// The commit the files are compared from.
    pub base: String,
    /// The change's head when read: what a review is given on.
    pub head: String,
    /// The change's commits, oldest first, whatever the range: what the picker offers.
    pub commits: Vec<ChangeCommit>,
    /// The files the range changes, in the source's order.
    pub files: Vec<ChangedFile>,
    /// The review threads on the change, on any of its files (untrusted text).
    pub threads: Vec<ReviewThread>,
    /// Files the source has but were not read: there were more than a review reads
    /// ([`Changes::files`] is shorter than the change). `None` when every file was read.
    pub files_left_out: Option<FilesLeftOut>,
}

/// Files a [`Changes`] left out, too many to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesLeftOut {
    /// How many files the change has, when the source says; `None` when it does not.
    pub total: Option<u32>,
}

/// One commit of a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeCommit {
    /// Its full id.
    pub sha: String,
    /// Its message's first line (untrusted).
    pub title: String,
    /// Who wrote it, as the source names them.
    pub author: Option<String>,
    /// When it was written.
    pub at: Option<Timestamp>,
}

impl ChangeCommit {
    /// Its short id, as git shows it: the first seven characters.
    #[must_use]
    pub fn short_sha(&self) -> &str {
        short_commit_id(&self.sha)
    }
}

/// How a file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    /// New.
    Added,
    /// Gone.
    Removed,
    /// Changed in place.
    Modified,
    /// Moved, and maybe changed: [`ChangedFile::old_path`] says from where.
    Renamed,
    /// Copied from another file, and maybe changed: [`ChangedFile::old_path`] says which.
    Copied,
}

/// One file a change changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    /// Its path after the change (before it, for a removed file).
    pub path: String,
    /// Its path before, when it moved.
    pub old_path: Option<String>,
    /// How it changed.
    pub status: FileStatus,
    /// Lines added.
    pub added: u32,
    /// Lines removed.
    pub removed: u32,
    /// Its hunks, as the source gives them (`@@ -1,3 +1,4 @@` and their lines); `None` when it
    /// is not shown: binary, too large for the source, or left out so the review stays light
    /// (see [`MAX_PATCH`] and [`MAX_PATCHES`]).
    pub patch: Option<String>,
}

/// The largest patch of one file a review keeps; a larger one is left out, said so.
pub const MAX_PATCH: usize = 512 * 1024;

/// The most patch text a review keeps over all its files; the files past it are listed without
/// their patch, said so.
pub const MAX_PATCHES: usize = 8 * 1024 * 1024;

impl ChangedFile {
    /// Its change as `git diff` writes it, for a diff to show: the header, then its hunks;
    /// `None` without a patch.
    #[must_use]
    pub fn git_patch(&self) -> Option<String> {
        let hunks = self.patch.as_deref()?;
        let old = self.old_path.as_deref().unwrap_or(&self.path);
        let (a, b) = (quoted("a/", old), quoted("b/", &self.path));
        let (from, to) = match self.status {
            FileStatus::Added => ("/dev/null".to_owned(), b.clone()),
            FileStatus::Removed => (a.clone(), "/dev/null".to_owned()),
            FileStatus::Modified | FileStatus::Renamed | FileStatus::Copied => (a.clone(), b.clone()),
        };
        let mut patch = format!("diff --git {a} {b}\n--- {from}\n+++ {to}\n");
        patch.push_str(hunks);
        if !patch.ends_with('\n') {
            patch.push('\n');
        }
        Some(patch)
    }
}

/// `prefix` and `path` as git writes a path in a patch's header: as is, or in double quotes with
/// C escapes when it holds a quote, a backslash or a control character (a path is untrusted: a
/// newline in it would start a line of its own).
fn quoted(prefix: &str, path: &str) -> String {
    use std::fmt::Write as _;
    if !path.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
        return format!("{prefix}{path}");
    }
    let mut quoted = String::from("\"");
    for c in prefix.chars().chain(path.chars()) {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            c if c.is_control() => {
                let mut bytes = [0u8; 4];
                for byte in c.encode_utf8(&mut bytes).bytes() {
                    let _ = write!(quoted, "\\{byte:03o}");
                }
            }
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// Lines added and removed in `hunks` (a file's patch, as [`ChangedFile::patch`]).
#[must_use]
pub fn count_lines(hunks: &str) -> (u32, u32) {
    // Header lines (`--- a/x`, `+++ b/x`) come before the first hunk only; inside one, a line
    // starting `---` is a removed `--…`.
    let mut in_hunk = false;
    let (mut added, mut removed) = (0, 0);
    for line in hunks.lines() {
        if line.starts_with("@@") {
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        match line.as_bytes().first() {
            Some(b'+') => added += 1,
            Some(b'-') => removed += 1,
            _ => {}
        }
    }
    (added, removed)
}

/// Where line `line` of side `side` is in `hunks` (a file's patch, as [`ChangedFile::patch`]):
/// its number before and after the change, both for an unchanged line, one for a line added or
/// removed; `None` when the hunks do not show it.
#[must_use]
pub fn line_in_patch(hunks: &str, side: Side, line: u32) -> Option<(Option<u32>, Option<u32>)> {
    patch_lines(hunks)
        .find(|at| at.on(side) == Some(line))
        .map(|at| (at.old, at.new))
}

/// A line of a patch's hunks: which hunk it is in (from 0), its number before and after the
/// change (both for an unchanged line), the numbers the next line of each side has from it on,
/// and its text with its sign.
struct PatchLine<'a> {
    hunk: usize,
    old: Option<u32>,
    new: Option<u32>,
    next: (u32, u32),
    text: &'a str,
}

impl PatchLine<'_> {
    /// Its number on side `side`, when it is there.
    fn on(&self, side: Side) -> Option<u32> {
        match side {
            Side::Old => self.old,
            Side::New => self.new,
        }
    }
}

/// The lines of `hunks` (a file's patch, as [`ChangedFile::patch`]), in order: what comes before
/// the first hunk (`diff --git`, `---`/`+++`, "Binary files … differ") is no line of the file, nor
/// a "\ No newline at end of file"; a hunk whose header cannot be read ends them.
fn patch_lines(hunks: &str) -> impl Iterator<Item = PatchLine<'_>> {
    let (mut old, mut new) = (0u32, 0u32);
    let mut hunk: Option<usize> = None;
    let mut broken = false;
    hunks
        .lines()
        .map_while(move |text| {
            if broken {
                return None;
            }
            if let Some(header) = text.strip_prefix("@@ ") {
                let mut ranges = header.split(' ');
                let start =
                    |range: Option<&str>, sign: char| range?.strip_prefix(sign)?.split(',').next()?.parse::<u32>().ok();
                match (start(ranges.next(), '-'), start(ranges.next(), '+')) {
                    (Some(from), Some(to)) => (old, new) = (from, to),
                    _ => broken = true,
                }
                hunk = Some(hunk.map_or(0, |hunk| hunk + 1));
                return Some(None);
            }
            let Some(hunk) = hunk else { return Some(None) };
            let (at_old, at_new) = match text.as_bytes().first() {
                Some(b'+') => (None, Some(new)),
                Some(b'-') => (Some(old), None),
                Some(b'\\') => return Some(None),
                _ => (Some(old), Some(new)),
            };
            let next = (old, new);
            old += u32::from(at_old.is_some());
            new += u32::from(at_new.is_some());
            Some(Some(PatchLine {
                hunk,
                old: at_old,
                new: at_new,
                next,
                text,
            }))
        })
        .flatten()
}

/// The lines `first` to `last` of side `side` in `hunks` (a file's patch, as
/// [`ChangedFile::patch`]), with up to `context` lines before and after them, as a hunk of its
/// own: its header says where it starts and how many lines it holds on each side. Within the hunk
/// showing `last`: lines from `first` the hunk does not show are left out. `None` when the hunks
/// do not show `last`.
#[must_use]
pub fn patch_excerpt(hunks: &str, side: Side, first: u32, last: u32, context: usize) -> Option<String> {
    use std::fmt::Write as _;
    let lines: Vec<PatchLine<'_>> = patch_lines(hunks).collect();
    let end = lines.iter().position(|at| at.on(side) == Some(last))?;
    let hunk = lines[end].hunk;
    let hunk_start = lines.iter().position(|at| at.hunk == hunk).unwrap_or(end);
    let start = lines[hunk_start..=end]
        .iter()
        .position(|at| at.on(side) == Some(first))
        .map_or(hunk_start, |at| hunk_start + at);
    let hunk_end = lines.iter().rposition(|at| at.hunk == hunk).unwrap_or(end);
    let (from, to) = (
        start.saturating_sub(context).max(hunk_start),
        (end + context).min(hunk_end),
    );
    let shown = &lines[from..=to];
    // Where each side starts, and how many of its lines are here: none, the line before where
    // they would be, as git writes an empty range.
    let range = |count: usize, next: u32| match count {
        0 => format!("{},0", next.saturating_sub(1)),
        1 => next.to_string(),
        count => format!("{next},{count}"),
    };
    let (old, new) = shown[0].next;
    let mut excerpt = format!(
        "@@ -{} +{} @@\n",
        range(shown.iter().filter(|at| at.old.is_some()).count(), old),
        range(shown.iter().filter(|at| at.new.is_some()).count(), new),
    );
    for at in shown {
        let _ = writeln!(excerpt, "{}", at.text);
    }
    Some(excerpt)
}

/// Keeps the patches of `files` within [`MAX_PATCH`] each and [`MAX_PATCHES`] in all: a patch
/// larger than the first is dropped (spending nothing of the second), and from the first that
/// would pass the second, every one after it (their files stay, their counts too).
pub fn bound_patches(files: &mut [ChangedFile]) {
    let mut kept = 0usize;
    let mut full = false;
    for file in files {
        let Some(len) = file.patch.as_ref().map(String::len) else {
            continue;
        };
        // Too large alone: it goes, and spends nothing of the others' budget.
        if len > MAX_PATCH {
            file.patch = None;
            continue;
        }
        full = full || kept.saturating_add(len) > MAX_PATCHES;
        if full {
            file.patch = None;
        } else {
            kept += len;
        }
    }
}

/// A review thread: comments on lines of a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewThread {
    /// The source's id for it: what a reply names.
    pub id: String,
    /// The file.
    pub path: String,
    /// Which side of the diff its lines are on.
    pub side: Side,
    /// Its last (or only) line in the change as it is; `None` when the line is gone (outdated).
    pub line: Option<u32>,
    /// Its first line, when it spans several.
    pub start_line: Option<u32>,
    /// It was written on lines the change has changed since.
    pub outdated: bool,
    /// Someone marked it resolved.
    pub resolved: bool,
    /// Its comments, oldest first (untrusted).
    pub comments: Vec<Comment>,
}

/// A line comment the user is writing, kept here until the review is submitted (or discarded).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewDraft {
    /// Its id here.
    pub id: i64,
    /// The pull or merge request.
    pub item: ItemKey,
    /// The file.
    pub path: String,
    /// Which side of the diff.
    pub side: Side,
    /// First line, when it spans several.
    pub start_line: Option<u32>,
    /// Last (or only) line.
    pub line: u32,
    /// What the user wrote.
    pub body: String,
    /// When it was first written.
    pub created_at: Timestamp,
    /// When it was last changed.
    pub updated_at: Timestamp,
}

/// A comment of a review the user picked to give an agent: a thread posted, or one of their
/// drafts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewComment {
    /// A thread as the source has it (untrusted).
    Thread(ReviewThread),
    /// The user's comment, not posted yet.
    Draft(ReviewDraft),
}

impl ReviewDraft {
    /// The line comment it becomes in a submitted review.
    #[must_use]
    pub fn line_comment(&self) -> crate::LineComment {
        crate::LineComment {
            path: self.path.clone(),
            side: self.side,
            start_line: self.start_line,
            line: self.line,
            body: self.body.clone(),
        }
    }
}

/// A line comment to keep as a draft: [`ReviewDraft`] before it has an id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewReviewDraft {
    /// The pull or merge request.
    pub item: ItemKey,
    /// The file.
    pub path: String,
    /// Which side of the diff.
    pub side: Side,
    /// First line, when it spans several.
    pub start_line: Option<u32>,
    /// Last (or only) line.
    pub line: u32,
    /// What the user wrote.
    pub body: String,
}

/// `sha` as git shows it short: its first seven characters.
#[must_use]
pub fn short_commit_id(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Whether `sha`, from a source or the user's pick, names a commit and nothing else: 7 to 64 hex
/// digits, so it can go into an endpoint's path.
#[must_use]
pub fn is_commit_id(sha: &str) -> bool {
    (7..=64).contains(&sha.len()) && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(status: FileStatus, old_path: Option<&str>, patch: &str) -> ChangedFile {
        ChangedFile {
            path: "src/new.rs".into(),
            old_path: old_path.map(str::to_owned),
            status,
            added: 1,
            removed: 0,
            patch: Some(patch.into()),
        }
    }

    #[test]
    fn a_files_git_patch_has_the_header_a_diff_reads() {
        let modified = file(FileStatus::Modified, None, "@@ -1 +1,2 @@\n a\n+b");
        assert_eq!(
            modified.git_patch().unwrap(),
            "diff --git a/src/new.rs b/src/new.rs\n--- a/src/new.rs\n+++ b/src/new.rs\n@@ -1 +1,2 @@\n a\n+b\n"
        );
        let added = file(FileStatus::Added, None, "@@ -0,0 +1 @@\n+b\n");
        assert!(added.git_patch().unwrap().contains("--- /dev/null\n+++ b/src/new.rs\n"));
        let renamed = file(FileStatus::Renamed, Some("src/old.rs"), "@@ -1 +1 @@\n-a\n+b\n");
        assert!(
            renamed
                .git_patch()
                .unwrap()
                .starts_with("diff --git a/src/old.rs b/src/new.rs\n--- a/src/old.rs\n+++ b/src/new.rs\n")
        );
        let hidden = ChangedFile { patch: None, ..added };
        assert_eq!(hidden.git_patch(), None);
    }

    #[test]
    fn a_patch_too_large_alone_does_not_spend_the_budget_of_the_others() {
        let sized = |len: usize| file(FileStatus::Modified, None, &"x".repeat(len));
        // An early lockfile larger than the whole budget: its patch alone goes.
        let mut files = vec![sized(MAX_PATCHES + 1), sized(10), sized(MAX_PATCH + 1), sized(10)];
        bound_patches(&mut files);
        let kept: Vec<bool> = files.iter().map(|file| file.patch.is_some()).collect();
        assert_eq!(kept, [false, true, false, true]);
    }

    #[test]
    fn a_removed_or_added_line_looking_like_a_header_is_counted() {
        // A removed SQL comment, an added `++count;`, a removed YAML rule.
        let hunks = "@@ -1,3 +1,2 @@\n--- note\n+++count;\n----\n keep\n";
        assert_eq!(count_lines(hunks), (1, 2));
        // Headers before the first hunk are not lines.
        assert_eq!(count_lines("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n"), (1, 1));
    }

    #[test]
    fn a_path_with_control_characters_is_quoted_as_git_does() {
        let file = ChangedFile {
            path: "evil\nrm -rf \"x\".rs".into(),
            ..file(FileStatus::Modified, None, "@@ -1 +1 @@\n-a\n+b\n")
        };
        let patch = file.git_patch().unwrap();
        let header: Vec<&str> = patch.lines().take(3).collect();
        assert_eq!(
            header,
            [
                r#"diff --git "a/evil\nrm -rf \"x\".rs" "b/evil\nrm -rf \"x\".rs""#,
                r#"--- "a/evil\nrm -rf \"x\".rs""#,
                r#"+++ "b/evil\nrm -rf \"x\".rs""#,
            ]
        );
    }

    #[test]
    fn a_copied_file_is_diffed_against_where_it_was_copied_from() {
        let copied = file(FileStatus::Copied, Some("src/old.rs"), "@@ -1 +1 @@\n-a\n+b\n");
        assert!(
            copied
                .git_patch()
                .unwrap()
                .starts_with("diff --git a/src/old.rs b/src/new.rs\n--- a/src/old.rs\n+++ b/src/new.rs\n")
        );
    }

    #[test]
    fn a_line_is_found_on_both_sides_when_unchanged_and_on_its_own_otherwise() {
        let hunks = "@@ -10,4 +10,5 @@ fn a()\n keep\n-gone\n+new\n+more\n same\n\\ No newline at end of file\n@@ -30 +31 @@\n-x\n+y\n";
        assert_eq!(line_in_patch(hunks, Side::New, 10), Some((Some(10), Some(10))));
        assert_eq!(line_in_patch(hunks, Side::Old, 11), Some((Some(11), None)));
        assert_eq!(line_in_patch(hunks, Side::New, 12), Some((None, Some(12))));
        assert_eq!(line_in_patch(hunks, Side::New, 13), Some((Some(12), Some(13))));
        assert_eq!(line_in_patch(hunks, Side::Old, 12), Some((Some(12), Some(13))));
        assert_eq!(line_in_patch(hunks, Side::New, 31), Some((None, Some(31))));
        assert_eq!(line_in_patch(hunks, Side::New, 20), None, "between hunks");
        assert_eq!(line_in_patch("", Side::New, 1), None);
    }

    #[test]
    fn lines_before_the_first_hunk_are_not_in_the_diff() {
        let binary = "Binary files a/logo.png and b/logo.png differ\n";
        assert_eq!(line_in_patch(binary, Side::New, 0), None);
        assert_eq!(line_in_patch(binary, Side::Old, 0), None);
        let headed = "diff --git a/x b/x\nindex 1..2\nmode\n--- a/x\n+++ b/x\n@@ -5 +5 @@\n-a\n+b\n";
        for line in 0..5 {
            assert_eq!(line_in_patch(headed, Side::New, line), None, "a header line");
            assert_eq!(line_in_patch(headed, Side::Old, line), None, "a header line");
        }
        assert_eq!(line_in_patch(headed, Side::New, 5), Some((None, Some(5))));
    }

    #[test]
    fn an_excerpt_is_the_lines_asked_with_their_context_as_a_hunk_of_its_own() {
        let hunks = "@@ -10,6 +10,7 @@ fn a()\n one\n two\n-gone\n+new\n+more\n three\n four\n\\ No newline at end of file\n@@ -30 +31 @@\n-x\n+y\n";
        // Lines 12–13 after the change, one line around them.
        assert_eq!(
            patch_excerpt(hunks, Side::New, 12, 13, 1).as_deref(),
            Some("@@ -12,2 +12,3 @@\n-gone\n+new\n+more\n three\n")
        );
        // One line before the change, more context than the hunk has: the hunk, no further.
        assert_eq!(
            patch_excerpt(hunks, Side::Old, 12, 12, 9).as_deref(),
            Some("@@ -10,5 +10,6 @@\n one\n two\n-gone\n+new\n+more\n three\n four\n")
        );
        // An added line alone: no line before the change in it.
        assert_eq!(
            patch_excerpt(hunks, Side::New, 31, 31, 0).as_deref(),
            Some("@@ -30,0 +31 @@\n+y\n")
        );
        // From a line in an earlier hunk: from where the last line's hunk starts.
        assert_eq!(
            patch_excerpt(hunks, Side::New, 10, 31, 0).as_deref(),
            Some("@@ -30 +31 @@\n-x\n+y\n")
        );
        assert_eq!(patch_excerpt(hunks, Side::New, 20, 20, 3), None, "between hunks");
        assert_eq!(patch_excerpt("", Side::New, 1, 1, 3), None);
    }

    #[test]
    fn lines_are_counted_from_the_hunks() {
        assert_eq!(count_lines("@@ -1,2 +1,3 @@\n a\n-b\n+c\n+d\n"), (2, 1));
        assert_eq!(count_lines(""), (0, 0));
    }

    #[test]
    fn a_patch_too_large_alone_or_past_the_total_is_dropped() {
        let sized = |len: usize| file(FileStatus::Modified, None, &"x".repeat(len));
        let fill = MAX_PATCHES / MAX_PATCH - 1;
        let mut files = vec![sized(10), sized(MAX_PATCH + 1)];
        files.extend((0..fill).map(|_| sized(MAX_PATCH)));
        files.extend([sized(MAX_PATCH), sized(1)]);
        bound_patches(&mut files);
        let kept: Vec<bool> = files.iter().map(|file| file.patch.is_some()).collect();
        let mut expected = vec![true, false];
        expected.extend((0..fill).map(|_| true));
        // Past the total: that one, and every one after, even a small one.
        expected.extend([false, false]);
        assert_eq!(kept, expected);
        assert!(files.iter().all(|file| file.added == 1), "the counts stay");
    }

    #[test]
    fn a_commit_id_is_hex_and_nothing_else() {
        assert!(is_commit_id("9513c4f"));
        assert!(is_commit_id(&"a".repeat(40)));
        for sha in ["", "abc", "9513c4g", "../main", "9513c4f/..", &"a".repeat(65)] {
            assert!(!is_commit_id(sha), "{sha}");
        }
    }

    #[test]
    fn a_short_sha_is_seven_characters() {
        let commit = ChangeCommit {
            sha: "9513c4f0000000".into(),
            title: String::new(),
            author: None,
            at: None,
        };
        assert_eq!(commit.short_sha(), "9513c4f");
    }

    #[test]
    fn a_range_reads_back_as_written() {
        let range = ChangeRange::Commits {
            first: "a".into(),
            last: "b".into(),
        };
        let json = serde_json::to_value(&range).unwrap();
        assert_eq!(json["range"], "commits");
        assert_eq!(serde_json::from_value::<ChangeRange>(json).unwrap(), range);
    }
}
