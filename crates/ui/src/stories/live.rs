//! Sample items for the stories: a directory of fake items and a resolver finding them in text,
//! as the app's are fed by the engine and the sources.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use gargouille_model::{
    Container, ItemKey, ItemLink, ItemRef as Which, ItemState, ItemType, LinkTarget, SourceIdentity,
};
use gpui_kit::{App, AppContext as _, Entity, Window};

use crate::live::{Directory, ItemDirectory, ItemSnapshot, ReferenceResolver, References, ShownLink};
use crate::samples;
use crate::{Menu, MenuItem};

/// One sample item.
struct Sample {
    key: fn() -> ItemKey,
    item_type: ItemType,
    state: ItemState,
    title: &'static str,
    reference: &'static str,
    url: &'static str,
    source: SourceIdentity,
}

static SAMPLES: [Sample; 8] = [
    Sample {
        key: || ItemKey::change("github", "github.com", "acme/widget", 42),
        item_type: ItemType::PullRequest,
        state: ItemState::Open,
        title: "Add a cache in front of the notifications reader",
        reference: "acme/widget#42",
        url: "https://github.com/acme/widget/pull/42",
        source: samples::GITHUB,
    },
    Sample {
        key: || ItemKey::change("github", "github.com", "acme/widget", 40),
        item_type: ItemType::PullRequest,
        state: ItemState::Merged,
        title: "Read notifications in pages",
        reference: "acme/widget#40",
        url: "https://github.com/acme/widget/pull/40",
        source: samples::GITHUB,
    },
    Sample {
        key: || ItemKey::issue("github", "github.com", "acme/widget", 7),
        item_type: ItemType::Issue,
        state: ItemState::Closed,
        title: "Notifications are read twice after a restart",
        reference: "acme/widget#7",
        url: "https://github.com/acme/widget/issues/7",
        source: samples::GITHUB,
    },
    Sample {
        key: || ItemKey::change("gitlab", "gitlab.com", "acme/infra", 88),
        item_type: ItemType::MergeRequest,
        state: ItemState::Open,
        title: "Add the 1.3 release files",
        reference: "acme/infra!88",
        url: "https://gitlab.com/acme/infra/-/merge_requests/88",
        source: samples::GITLAB,
    },
    Sample {
        key: || ItemKey::change("gitlab", "gitlab.com", "acme/infra", 103),
        item_type: ItemType::MergeRequest,
        state: ItemState::Draft,
        title: "Build the images in parallel",
        reference: "acme/infra!103",
        url: "https://gitlab.com/acme/infra/-/merge_requests/103",
        source: samples::GITLAB,
    },
    Sample {
        key: || ItemKey::ticket("jira", "issues.example.com", "KEY-1288"),
        item_type: ItemType::Ticket,
        state: ItemState::Open,
        title: "Ship the 1.3 release",
        reference: "KEY-1288",
        url: "https://issues.example.com/browse/KEY-1288",
        source: samples::JIRA,
    },
    Sample {
        key: || ItemKey::stack("github", "github.com", "acme/widget", 1065),
        item_type: ItemType::Stack,
        state: ItemState::Open,
        title: "Stack of 11 pull requests",
        reference: "acme/widget#1065",
        url: "https://github.com/acme/widget/stack/1065",
        source: samples::GITHUB,
    },
    Sample {
        key: || ItemKey::stack("github", "github.com", "acme/widget", 1031),
        item_type: ItemType::Stack,
        state: ItemState::Merged,
        title: "Stack of 3 pull requests",
        reference: "acme/widget#1031",
        url: "https://github.com/acme/widget/stack/1031",
        source: samples::GITHUB,
    },
];

fn state_label(state: ItemState) -> &'static str {
    match state {
        ItemState::Open => "Open",
        ItemState::Draft => "Draft",
        ItemState::Merged => "Merged",
        ItemState::Closed => "Closed",
        ItemState::Done => "Done",
        ItemState::Unknown => "Unknown",
    }
}

/// The sample items, one entity each, made the first time they are asked for.
#[derive(Default)]
struct SampleDirectory {
    items: RefCell<BTreeMap<ItemKey, Entity<ItemSnapshot>>>,
}

impl ItemDirectory for SampleDirectory {
    fn item(&self, key: &ItemKey, cx: &mut App) -> Option<Entity<ItemSnapshot>> {
        if let Some(entity) = self.items.borrow().get(key) {
            return Some(entity.clone());
        }
        let sample = SAMPLES.iter().find(|sample| (sample.key)() == *key)?;
        let snapshot = ItemSnapshot {
            key: key.clone(),
            item_type: sample.item_type,
            state: sample.state,
            title: sample.title.into(),
            reference: sample.reference.into(),
            state_label: state_label(sample.state).into(),
            source: sample.source,
            words: None,
            detail: None,
            progress: None,
        };
        let snapshot = match sample.item_type {
            ItemType::Stack => super::stack::told(snapshot),
            _ => snapshot,
        };
        let entity = cx.new(|_| snapshot);
        self.items.borrow_mut().insert(key.clone(), entity.clone());
        Some(entity)
    }

    fn open(&self, _key: &ItemKey, _link: Option<&ItemLink>, _window: &mut Window, _cx: &mut App) {}

    fn suggest(&self, query: &str, _cx: &mut App) -> Vec<ItemKey> {
        let query = query.to_lowercase();
        SAMPLES
            .iter()
            // Typed after `@` or `#`, an item: a stack is named by its link.
            .filter(|sample| sample.item_type != ItemType::Stack)
            .filter(|sample| {
                sample.reference.to_lowercase().contains(&query) || sample.title.to_lowercase().contains(&query)
            })
            .map(|sample| (sample.key)())
            .collect()
    }

    fn menu(&self, _key: &ItemKey, _link: Option<&ItemLink>, _window: &mut Window, _cx: &mut App) -> Menu {
        Menu::new()
            .item(MenuItem::new("Open"))
            .item(MenuItem::new("Open in browser"))
            .separator()
            .item(MenuItem::new("Copy reference"))
            .item(MenuItem::new("Copy link"))
    }
}

/// Finds the sample items by their reference, their link, or a bare `#N`/`!N` of the home
/// container, as a source would.
struct SampleResolver;

impl ReferenceResolver for SampleResolver {
    fn find(&self, text: &str, home: Option<&Container>) -> Vec<(Range<usize>, ItemKey)> {
        let mut found: Vec<(Range<usize>, ItemKey)> = Vec::new();
        for sample in &SAMPLES {
            let key = (sample.key)();
            let mut written = vec![sample.reference.to_owned()];
            // A link to it, whatever it points at there.
            written.extend(text.match_indices(sample.url).map(|(start, _)| {
                let rest = &text[start..];
                let end = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))
                    .unwrap_or(rest.len());
                rest[..end].trim_end_matches(['.', ',', ')']).to_owned()
            }));
            if home.is_some_and(|home| *home == Container::from(&key)) {
                match key.item() {
                    Which::Change(number) if key.kind() == "gitlab" => written.push(format!("!{number}")),
                    Which::Issue(number) | Which::Change(number) | Which::Stack(number) => {
                        written.push(format!("#{number}"));
                    }
                    Which::Ticket(_) => {}
                }
            }
            for form in written {
                for (start, _) in text.match_indices(&form) {
                    let range = start..start + form.len();
                    let bounded = |at: Option<char>| at.is_none_or(|c| !c.is_alphanumeric() && c != '/' && c != '#');
                    if !bounded(text[..range.start].chars().next_back()) || !bounded(text[range.end..].chars().next()) {
                        continue;
                    }
                    if found
                        .iter()
                        .all(|(other, _)| other.end <= range.start || range.end <= other.start)
                    {
                        found.push((range, key.clone()));
                    }
                }
            }
        }
        found.sort_by_key(|(range, _)| range.start);
        found
    }

    fn link(&self, url: &str) -> Option<ShownLink> {
        SAMPLES.iter().find_map(|sample| {
            let tail = url.strip_prefix(sample.url)?;
            // `…/pull/420` is another item's.
            if tail.starts_with(char::is_alphanumeric) {
                return None;
            }
            let target = target(tail);
            Some(ShownLink {
                words: target.as_ref().map(|target| words(target).into()),
                link: ItemLink {
                    key: (sample.key)(),
                    target,
                    url: url.to_owned(),
                },
            })
        })
    }
}

/// What `tail`, after an item's address, points at in it, as the sources read theirs.
fn target(tail: &str) -> Option<LinkTarget> {
    let id = |prefix: &str| tail.strip_prefix(prefix).map(str::to_owned);
    id("#issuecomment-")
        .or_else(|| id("#note_"))
        .or_else(|| id("?focusedCommentId="))
        .map(LinkTarget::Comment)
        .or_else(|| id("#discussion_r").map(LinkTarget::CodeComment))
        .or_else(|| id("#pullrequestreview-").map(LinkTarget::Review))
        .or_else(|| id("/changes#diff-").map(LinkTarget::File))
        .or_else(|| id("/changes/").map(LinkTarget::Commit))
        .or_else(|| (tail == "/changes").then_some(LinkTarget::Files))
        .or_else(|| (tail == "/commits").then_some(LinkTarget::Commits))
}

/// `target` in English, as the app words it.
fn words(target: &LinkTarget) -> String {
    match target {
        LinkTarget::Comment(_) => "(comment)".to_owned(),
        LinkTarget::CodeComment(_) => "(code comment)".to_owned(),
        LinkTarget::Review(_) => "(review)".to_owned(),
        LinkTarget::Files => "(files)".to_owned(),
        LinkTarget::File(_) => "(file)".to_owned(),
        LinkTarget::Commit(id) => format!("(commit {})", id.get(..7).unwrap_or(id)),
        LinkTarget::Commits => "(commits)".to_owned(),
    }
}

/// Sets the sample directory and resolver, once.
pub(super) fn install(cx: &mut App) {
    if !cx.has_global::<Directory>() {
        cx.set_global(Directory(Rc::new(SampleDirectory::default())));
        cx.set_global(References(Rc::new(SampleResolver)));
    }
}

/// The address of a sample item, by its reference.
pub(super) fn url(reference: &str) -> &'static str {
    sample(reference).url
}

/// The key of a sample item, by its reference.
pub(super) fn key(reference: &str) -> ItemKey {
    (sample(reference).key)()
}

fn sample(reference: &str) -> &'static Sample {
    SAMPLES
        .iter()
        .find(|sample| sample.reference == reference)
        .expect("a sample reference")
}
