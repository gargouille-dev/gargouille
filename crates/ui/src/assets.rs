use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::RwLock;

use gargouille_model::SourceIdentity;

use gpui_kit::assets::icon_assets;
use gpui_kit::{AssetSource, SharedString};

icon_assets!(
    Icons,
    [
        ArrowRightLeft,
        Brain,
        Circle,
        CircleDashed,
        CirclePause,
        FilePen,
        MessageCircle,
        MessageCircleQuestionMark,
        Repeat,
        Reply,
        ShieldCheck,
        ShieldQuestionMark,
        SquareSlash,
        Trash,
        Wrench,
        CircleCheckBig,
        CircleDot,
        CircleSlash,
        CircleQuestionMark,
        Clock,
        ListChecks,
        GitCommitHorizontal,
        GitBranch,
        FolderGit2,
        FileDiff,
        Link,
        GitMerge,
        GitPullRequest,
        GitPullRequestClosed,
        GitPullRequestDraft,
        // A stack of changes, each made on the one before.
        Layers,
        Sparkles,
        ListFilter,
        SquarePlus,
        Ticket,
        TicketCheck,
        // A ticket closed without being done, as an issue closed as not planned is slashed.
        TicketSlash,
        // Renaming something: a session, a view.
        Pencil,
        // Ending a session for good (closing it, not stopping a turn).
        Power,
        // Settings: the connections section.
        Plug,
        // An AI provider's row: an endpoint serving models.
        Server,
        // Reviewing a change: its folders folded all at once, the comments on its files.
        ChevronsDownUp,
        MessageSquare,
        // A comment on a whole file; adding a reaction to a comment.
        MessageSquarePlus,
        FaceSlightlySmilingPlus,
        // Where a new session runs: a new worktree, a repository to clone. A scratch folder is
        // a plain `Folder`, as a session's head shows it, and no match is `Search`, as the other
        // empty states.
        GitBranchPlus,
        Download,
        // A view shown as a list; a filter on labels.
        List,
        Tag,
        // Previewing an image.
        ZoomIn,
        ZoomOut,
        ChevronLeft,
        Copy,
        ImageOff,
        // What an agent did with an image.
        Image,
        Scan,
        // Where a session runs: this computer, a sandbox; what it may do to its repository.
        Monitor,
        Box,
        Lock,
        LockOpen,
    ]
);

/// The marks of the sources, by path: each source crate gives its own (`SourceIdentity::mark`),
/// registered the first time one is drawn.
static MARKS: RwLock<BTreeMap<String, &'static [u8]>> = RwLock::new(BTreeMap::new());

/// The asset path of `source`'s mark, registering it on first use.
pub(crate) fn source_mark(source: &SourceIdentity) -> SharedString {
    let path = format!("sources/{}.svg", source.id);
    let known = MARKS.read().is_ok_and(|marks| marks.contains_key(&path));
    if !known && let Ok(mut marks) = MARKS.write() {
        marks.insert(path.clone(), source.mark);
    }
    path.into()
}

/// The app's assets: gpui-kit's own (its components' icons), then the icons our components add.
/// Register it with `application().with_assets(Assets)`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        // Ours first: gpui-kit's source fails, rather than finding nothing, on a path it lacks.
        if let Some(svg) = MARKS.read().ok().and_then(|marks| marks.get(path).copied()) {
            return Ok(Some(Cow::Borrowed(svg)));
        }
        match Icons.load(path)? {
            Some(found) => Ok(Some(found)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(Icons.list(path)?);
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::IconNamed as _;

    use super::*;

    #[test]
    fn our_icons_and_the_kits_both_load() {
        for path in [
            gpui_kit::assets::IconName::GitPullRequest.path(),
            gpui_kit::assets::IconName::Ticket.path(),
            gpui_kit::assets::IconName::Pencil.path(),
            gpui_kit::assets::IconName::Power.path(),
            gpui_kit::component::IconName::Inbox.path(),
        ] {
            assert!(Assets.load(&path).unwrap().is_some_and(|svg| !svg.is_empty()), "{path}");
        }
    }

    /// Every icon the workspace's crates name (`IconName::` and a variant), found in their
    /// sources and tests.
    fn icons_named() -> std::collections::BTreeSet<String> {
        fn walk(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for path in entries.flatten().map(|entry| entry.path()) {
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|ext| ext == "rs")
                    && let Ok(text) = std::fs::read_to_string(&path)
                {
                    for (at, _) in text.match_indices("IconName::") {
                        let name: String = text[at + "IconName::".len()..]
                            .chars()
                            .take_while(char::is_ascii_alphanumeric)
                            .collect();
                        if name.starts_with(|c: char| c.is_ascii_uppercase()) && name != "ALL" {
                            found.insert(name);
                        }
                    }
                }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("the crates directory");
        let mut found = std::collections::BTreeSet::new();
        for krate in std::fs::read_dir(crates).expect("the crates").flatten() {
            walk(&krate.path().join("src"), &mut found);
            walk(&krate.path().join("tests"), &mut found);
        }
        found
    }

    #[test]
    fn every_icon_the_crates_name_is_drawn() {
        use gpui_kit::assets::IconName;
        let named = icons_named();
        assert!(named.contains("GitPullRequest"), "the scan finds them: {named:?}");
        let blank: Vec<_> = named
            .iter()
            .filter(|name| {
                // A name that is no icon is the compiler's to refuse.
                IconName::ALL
                    .iter()
                    .find(|icon| format!("{icon:?}") == **name)
                    .is_some_and(|icon| {
                        !Assets
                            .load(&icon.path())
                            .is_ok_and(|svg| svg.is_some_and(|svg| !svg.is_empty()))
                    })
            })
            .collect();
        assert!(
            blank.is_empty(),
            "drawn blank: register them in `icon_assets!`: {blank:?}"
        );
    }
}
