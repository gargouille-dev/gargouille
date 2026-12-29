//! The items the design system shows live (chips in text, `@` suggestions, references in
//! questions and tool output), and the resolver finding them in text: what `gargouille-ui`'s
//! [`live`](gargouille_ui::live) globals read, kept by the bridge.
//!
//! **One entity per item, made by the bridge, never while drawing.** The bridge reads the inbox
//! (every item, done too) in its change batch; in the same update it makes the entity of each
//! item it did not know, and replaces the snapshot of each one that changed: a pull request
//! merged changes in every text naming it in the frame its inbox row changes. Components call
//! [`LiveItems::item`] while they draw: it only looks up, so no entity is made in `render`; an
//! item the inbox does not hold is `None` (the components draw its text). An item leaving the
//! inbox leaves the directory.
//!
//! **An item no feed brought is read by its key.** Looking up an item the directory does not
//! hold asks the bridge for it ([`LiveItems::item`]: a linked item, a reference in a text, a
//! pasted link), once a minute at most per key; the bridge reads it through the engine when the
//! asks settle, a few at a time ([`Engine::fetch_item`]), and the item read joins the directory
//! in the batch its change is published in, out of the inbox.
//!
//! **What the stacks shown hold** is kept beside them ([`LiveItems::stack`]), read in the same
//! rounds: a change is known to be in a stack ([`LiveItems::stack_of`]) wherever it is drawn.
//!
//! **The reference context is built once** ([`Engine::reference_context`], on the engine's
//! threads) and read again only in a batch that touched items, feeds or connections; finding
//! references in a text is then [`Engine::find_references`] on it, synchronous and without a
//! read of the store. The [`revision`](ReferenceResolver::revision) changes when the context
//! does, or when items are learned or forgotten (a reference's likeliest item may be another
//! now), and every window is drawn again so texts are marked again. Revisions come from one
//! counter for the process, so two resolvers never have the same.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures::channel::mpsc;

use gargouille_engine::{Engine, Found, ReferenceContext};
use gargouille_model::{
    Container, Item, ItemKey, ItemRef, ItemState, ItemType, LinkTarget, SourceIdentity, Stack, StackProgress,
    short_commit_id,
};
use gargouille_ui::live::{ItemSnapshot, ReferenceResolver, ShownLink};
use gpui_kit::{App, AppContext as _, Entity, SharedString};

use super::{GROUPS, Group, Row, stacks};
use crate::common::links::web_url;
use crate::text;

/// How many items an `@` suggests, at most.
pub const SUGGESTED: usize = 20;

/// How long an item not held is not asked for again.
pub const ASK_AGAIN: Duration = Duration::from_secs(60);

/// The next revision, for every resolver of the process.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_revision() -> u64 {
    NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// An item the directory knows.
struct Known {
    entity: Entity<ItemSnapshot>,
    /// In the inbox (a feed lists it); else read by its key.
    in_inbox: bool,
    done: bool,
    /// Its group in the inbox (needs the user, later, done): what an `@` suggests first.
    group: Group,
    /// Its reference and title, lower case: what an `@` query is matched against.
    search: String,
    /// Its page on the web, when it has one.
    url: Option<SharedString>,
    /// How far it is, for a stack.
    stack: Option<StackProgress>,
}

/// The items shown live and the resolver of references: shared by the bridge, which feeds it,
/// and the app's [`Directory`](gargouille_ui::live::Directory) and
/// [`References`](gargouille_ui::live::References).
pub struct LiveItems {
    engine: Arc<Engine>,
    /// How each source's items are shown.
    sources: Vec<SourceIdentity>,
    items: RefCell<HashMap<ItemKey, Known>>,
    /// The known items in the inbox's order (needs the user first, newest first).
    order: RefCell<Vec<ItemKey>>,
    /// What the stacks of changes asked for hold.
    stacks: RefCell<HashMap<ItemKey, Rc<Stack>>>,
    context: RefCell<ReferenceContext>,
    revision: Cell<u64>,
    /// Where the items not held are asked for: the bridge reads them.
    wants: RefCell<Option<mpsc::UnboundedSender<ItemKey>>>,
    /// The items not held asked for, and when.
    asked: RefCell<HashMap<ItemKey, Instant>>,
    /// The inbox is sorted by the agent: the groups are named as it names them.
    agent: Cell<bool>,
}

impl std::fmt::Debug for LiveItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveItems")
            .field("items", &self.items.borrow().len())
            .field("revision", &self.revision.get())
            .finish_non_exhaustive()
    }
}

impl LiveItems {
    /// Nothing known yet, on `engine`.
    #[must_use]
    pub fn new(engine: Arc<Engine>) -> Self {
        let sources = engine.identities();
        Self {
            engine,
            sources,
            items: RefCell::default(),
            order: RefCell::default(),
            stacks: RefCell::default(),
            context: RefCell::default(),
            revision: Cell::new(next_revision()),
            wants: RefCell::default(),
            asked: RefCell::default(),
            agent: Cell::new(false),
        }
    }

    /// Asks `wants` for the items not held from now on (the bridge reads them).
    pub(super) fn set_wants(&self, wants: mpsc::UnboundedSender<ItemKey>) {
        *self.wants.borrow_mut() = Some(wants);
    }

    /// The entity of `key`, when the inbox holds it or it was read by its key. Only looks up:
    /// called while drawing; an item not held is asked for ([`ASK_AGAIN`]).
    #[must_use]
    pub fn item(&self, key: &ItemKey) -> Option<Entity<ItemSnapshot>> {
        let found = self.items.borrow().get(key).map(|known| known.entity.clone());
        if found.is_none() {
            self.want(key);
        }
        found
    }

    /// What stack `key` holds. Only looks up: called while drawing; one not read yet is asked for
    /// ([`ASK_AGAIN`]).
    #[must_use]
    pub fn stack(&self, key: &ItemKey) -> Option<Rc<Stack>> {
        if !matches!(key.item(), ItemRef::Stack(_)) {
            return None;
        }
        let held = self.stacks.borrow().get(key).cloned();
        if held.is_none() {
            self.want(key);
        }
        held
    }

    /// The stack change `key` is in, among those read, and what it holds: the newest, when it went
    /// from one to another.
    #[must_use]
    pub fn stack_of(&self, key: &ItemKey) -> Option<(ItemKey, Rc<Stack>)> {
        self.stacks
            .borrow()
            .iter()
            .filter(|(_, stack)| stack.changes.iter().any(|change| change.key == *key))
            .max_by_key(|(stack, _)| *stack)
            .map(|(key, stack)| (key.clone(), Rc::clone(stack)))
    }

    /// Whether `stack` is one that holds change `key`, as far as it was read; one not read yet is
    /// asked for.
    #[must_use]
    pub fn holds(&self, stack: &ItemKey, key: &ItemKey) -> bool {
        self.stack(stack)
            .is_some_and(|stack| stack.changes.iter().any(|change| change.key == *key))
    }

    /// How far stack `key` is: as what it holds says, else as it said itself. Only looks up.
    #[must_use]
    pub fn progress(&self, key: &ItemKey) -> Option<StackProgress> {
        let held = self.stacks.borrow().get(key).map(|stack| stack.progress());
        held.or_else(|| self.items.borrow().get(key).and_then(|known| known.stack))
    }

    /// The stacks read, to read again when changes were missed.
    pub(super) fn stack_keys(&self) -> Vec<ItemKey> {
        self.stacks.borrow().keys().cloned().collect()
    }

    /// Takes what `stacks` hold, as read now, and says it where they are shown; whether something
    /// changed.
    pub(super) fn set_stacks(&self, stacks: Vec<(ItemKey, Stack)>, cx: &mut App) -> bool {
        let mut changed = Vec::new();
        {
            let mut held = self.stacks.borrow_mut();
            for (key, stack) in stacks {
                if held.get(&key).is_none_or(|known| **known != stack) {
                    held.insert(key.clone(), Rc::new(stack));
                    changed.push(key);
                }
            }
        }
        for key in &changed {
            let entity = self.items.borrow().get(key).map(|known| known.entity.clone());
            if let Some(entity) = entity {
                entity.update(cx, |snapshot, cx| {
                    *snapshot = self.with_progress(snapshot.clone(), None);
                    cx.notify();
                });
            }
        }
        !changed.is_empty()
    }

    /// Asks for `key`, not held, unless it was lately or no source of its kind is configured.
    fn want(&self, key: &ItemKey) {
        if !self.sources.iter().any(|source| source.id == key.kind()) {
            return;
        }
        let wants = self.wants.borrow();
        let Some(wants) = wants.as_ref() else { return };
        let now = Instant::now();
        let mut asked = self.asked.borrow_mut();
        if asked.get(key).is_some_and(|at| now.duration_since(*at) < ASK_AGAIN) {
            return;
        }
        asked.retain(|_, at| now.duration_since(*at) < ASK_AGAIN);
        asked.insert(key.clone(), now);
        let _ = wants.unbounded_send(key.clone());
    }

    /// `key` was asked for but is not read: it may be asked for again at once.
    pub(super) fn forget_asked(&self, key: &ItemKey) {
        self.asked.borrow_mut().remove(key);
    }

    /// Any item not held may be asked for again at once: who can read it changed.
    pub(super) fn forget_all_asked(&self) {
        self.asked.borrow_mut().clear();
    }

    /// The inbox group `key` is in, and whether it is marked done; `None` when the inbox does not
    /// hold it (unknown, or read by its key).
    #[must_use]
    pub fn place(&self, key: &ItemKey) -> Option<(Group, bool)> {
        self.items
            .borrow()
            .get(key)
            .filter(|known| known.in_inbox)
            .map(|known| (known.group, known.done))
    }

    /// The page of `key` on the web, when it is held and has one. Only looks up.
    #[must_use]
    pub fn web_url(&self, key: &ItemKey) -> Option<SharedString> {
        self.items.borrow().get(key).and_then(|known| known.url.clone())
    }

    /// Whether the inbox's groups are the agent's ([`Group::sorted`]), as of the rows last taken.
    #[must_use]
    pub fn agent_sorted(&self) -> bool {
        self.agent.get()
    }

    /// The items held that the inbox does not: read by their key.
    pub(super) fn fetched_keys(&self) -> Vec<ItemKey> {
        self.items
            .borrow()
            .iter()
            .filter(|(_, known)| !known.in_inbox)
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Takes `items` read by their key (or changed since): each one the inbox does not hold joins
    /// the directory, or its snapshot is replaced. `true` when items were learned.
    pub(super) fn set_fetched(&self, items: &[Item], cx: &mut App) -> bool {
        let mut changed = Vec::new();
        let mut learned = false;
        {
            let mut map = self.items.borrow_mut();
            for item in items {
                let Some(snapshot) = self.snapshot(&item.key, item.item_type, item.state, item.title.clone().into())
                else {
                    continue;
                };
                let snapshot = self.with_progress(snapshot, item.stack);
                match map.get_mut(&item.key) {
                    // The inbox's row is what shows it.
                    Some(known) if known.in_inbox => {}
                    Some(known) => {
                        known.url = web_url(&item.url);
                        known.stack = item.stack;
                        if *known.entity.read(cx) != snapshot {
                            changed.push((known.entity.clone(), snapshot));
                        }
                    }
                    None => {
                        learned = true;
                        let search = format!("{} {}", snapshot.reference, snapshot.title).to_lowercase();
                        let entity = cx.new(|_| snapshot);
                        map.insert(
                            item.key.clone(),
                            Known {
                                entity,
                                in_inbox: false,
                                done: false,
                                group: Group::Done,
                                search,
                                url: web_url(&item.url),
                                stack: item.stack,
                            },
                        );
                    }
                }
            }
        }
        for (entity, snapshot) in changed {
            entity.update(cx, |current, cx| {
                *current = snapshot;
                cx.notify();
            });
        }
        learned
    }

    /// The items matching `query` (typed after `@`), [`SUGGESTED`] at most.
    #[must_use]
    pub fn suggest(&self, query: &str) -> Vec<ItemKey> {
        let items = self.items.borrow();
        let order = self.order.borrow();
        suggest(
            query,
            order
                .iter()
                .filter_map(|key| items.get(key).map(|known| (key, known.search.as_str(), known.group))),
        )
    }

    /// Takes the inbox's rows, as the bridge read them: an entity made for each new item, the
    /// snapshot of each changed one replaced (its views notified), the items gone forgotten; each
    /// in its group, sorted by the agent when `agent` ([`Group::sorted`]).
    /// `true` when items were learned or forgotten.
    pub(super) fn set_rows(&self, rows: &[Row], agent: bool, cx: &mut App) -> bool {
        self.agent.set(agent);
        let mut changed = Vec::new();
        let (learned, forgotten) = {
            let mut items = self.items.borrow_mut();
            let before = items.len();
            let mut learned = 0;
            let mut order = Vec::with_capacity(rows.len());
            let mut seen = HashSet::with_capacity(rows.len());
            for row in rows {
                let Some(snapshot) = self.snapshot(&row.key, row.item_type, row.state, row.title.clone()) else {
                    continue;
                };
                if !seen.insert(row.key.clone()) {
                    continue;
                }
                order.push(row.key.clone());
                let search = format!("{} {}", snapshot.reference, snapshot.title).to_lowercase();
                let group = Group::sorted(row, agent);
                if let Some(known) = items.get_mut(&row.key) {
                    known.in_inbox = true;
                    known.done = row.done;
                    known.group = group;
                    known.search = search;
                    known.url.clone_from(&row.url);
                    if *known.entity.read(cx) != snapshot {
                        changed.push((known.entity.clone(), snapshot));
                    }
                } else {
                    learned += 1;
                    let entity = cx.new(|_| snapshot);
                    items.insert(
                        row.key.clone(),
                        Known {
                            entity,
                            in_inbox: true,
                            done: row.done,
                            group,
                            search,
                            url: row.url.clone(),
                            // No feed lists stacks.
                            stack: None,
                        },
                    );
                }
            }
            // What leaves the inbox leaves; what was read by its key stays.
            items.retain(|key, known| !known.in_inbox || seen.contains(key));
            let forgotten = items.len() < before + learned;
            *self.order.borrow_mut() = order;
            (learned, forgotten)
        };
        // Outside the borrow: what a notification runs may look items up.
        for (entity, snapshot) in changed {
            entity.update(cx, |current, cx| {
                *current = snapshot;
                cx.notify();
            });
        }
        learned > 0 || forgotten
    }

    /// Takes a reference context read again; `true` when it changed.
    pub(super) fn set_context(&self, context: ReferenceContext) -> bool {
        let mut current = self.context.borrow_mut();
        if *current == context {
            return false;
        }
        *current = context;
        true
    }

    /// What finds references may have changed: texts are to be marked again.
    pub(super) fn bump(&self) {
        self.revision.set(next_revision());
    }

    /// The picture of item `key`; `None` for a kind this build does not know.
    fn snapshot(
        &self,
        key: &ItemKey,
        item_type: ItemType,
        state: ItemState,
        title: SharedString,
    ) -> Option<ItemSnapshot> {
        let source = *self.sources.iter().find(|source| source.id == key.kind())?;
        Some(ItemSnapshot {
            key: key.clone(),
            item_type,
            state,
            title,
            reference: self.engine.reference(key).into(),
            state_label: text(&format!("state.{}", state.as_str())),
            source,
            words: None,
            detail: None,
            progress: None,
        })
    }

    /// `snapshot` of a stack, saying how far it is: as what it holds says, else `progress`, as it
    /// said itself; as it is for any other item.
    fn with_progress(&self, snapshot: ItemSnapshot, progress: Option<StackProgress>) -> ItemSnapshot {
        let stacks = self.stacks.borrow();
        let held = stacks.get(&snapshot.key);
        let progress = held.map(|stack| stack.progress()).or(progress);
        ItemSnapshot {
            words: progress.map(stacks::words),
            detail: held.map(|stack| stacks::detail(stack)),
            progress: held.map(|stack| stacks::bar(stack)),
            ..snapshot
        }
    }
}

impl ReferenceResolver for LiveItems {
    fn find(&self, text: &str, home: Option<&Container>) -> Vec<(Range<usize>, ItemKey)> {
        // The context's home is this text's, for the time of the call: nothing is copied.
        let found = {
            let mut context = self.context.borrow_mut();
            context.home = home.cloned();
            let found = self.engine.find_references(text, &context);
            context.home = None;
            found
        };
        let items = self.items.borrow();
        likeliest(found, |key| items.contains_key(key))
    }

    /// Reads the link alone, neither the store nor the items known.
    fn link(&self, url: &str) -> Option<ShownLink> {
        let link = self.engine.link(url)?;
        let words = link.target.as_ref().map(target_words);
        Some(ShownLink { link, words })
    }

    fn revision(&self) -> u64 {
        self.revision.get()
    }
}

/// What a link points at in its item, in the user's words, as they follow the item's reference:
/// "(comment)".
fn target_words(target: &LinkTarget) -> SharedString {
    match target {
        LinkTarget::Comment(_) => text("link.comment"),
        LinkTarget::CodeComment(_) => text("link.code_comment"),
        LinkTarget::Review(_) => text("link.review"),
        LinkTarget::Files => text("link.files"),
        LinkTarget::File(_) => text("link.file"),
        LinkTarget::Commit(sha) => rust_i18n::t!("link.commit", sha = short_commit_id(sha))
            .into_owned()
            .into(),
        LinkTarget::Commits => text("link.commits"),
    }
}

/// Each span of `found` with its likeliest item: the first candidate the directory knows (a
/// GitHub `#12` is an issue or a pull request: the one Gargouille has), else the first.
fn likeliest(found: Vec<Found>, known: impl Fn(&ItemKey) -> bool) -> Vec<(Range<usize>, ItemKey)> {
    found
        .into_iter()
        .filter_map(|Found { range, mut candidates }| {
            let at = candidates.iter().position(&known).unwrap_or(0);
            (at < candidates.len()).then(|| (range, candidates.swap_remove(at)))
        })
        .collect()
}

/// The items of `items` (each with its lower-case reference and title, and its group in the
/// inbox, in the inbox's order) matching `query`: those whose reference holds it, then those
/// whose title does; each in its group's rank ([`Group::suggestion_rank`]); [`SUGGESTED`]
/// at most. An empty query suggests what is not done.
fn suggest<'a>(query: &str, items: impl Iterator<Item = (&'a ItemKey, &'a str, Group)>) -> Vec<ItemKey> {
    let query = query.trim().to_lowercase();
    // (by reference, by title) × the inbox's groups
    let mut tiers: [Vec<ItemKey>; 2 * GROUPS] = Default::default();
    for (key, search, group) in items {
        let (reference, _) = search.split_once(' ').unwrap_or((search, ""));
        let tier = if reference.contains(&query) {
            0
        } else if search.contains(&query) {
            1
        } else {
            continue;
        };
        let tier = tier * GROUPS + group.suggestion_rank();
        if query.is_empty() && group == Group::Done {
            continue;
        }
        if tiers[tier].len() < SUGGESTED {
            tiers[tier].push(key.clone());
        }
        // The best tier full: nothing after can come before it.
        if tiers[0].len() >= SUGGESTED {
            break;
        }
    }
    tiers.into_iter().flatten().take(SUGGESTED).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(path: &str, number: u64) -> ItemKey {
        ItemKey::change("fake", "example.com", path, number)
    }

    #[test]
    fn a_reference_is_the_item_gargouille_knows_among_its_candidates() {
        let issue = ItemKey::issue("fake", "example.com", "acme/widget", 12);
        let change = key("acme/widget", 12);
        let found = vec![Found {
            range: 4..18,
            candidates: vec![issue.clone(), change.clone()],
        }];
        assert_eq!(likeliest(found.clone(), |key| *key == change), [(4..18, change)]);
        assert_eq!(likeliest(found, |_| false), [(4..18, issue)], "none known: the first");
        assert_eq!(
            likeliest(
                vec![Found {
                    range: 0..1,
                    candidates: Vec::new()
                }],
                |_| true
            ),
            []
        );
    }

    #[test]
    fn a_link_says_what_it_points_at_in_brackets() {
        let id = || "8011390040".to_owned();
        for (target, words) in [
            (LinkTarget::Comment(id()), "(comment)"),
            (LinkTarget::CodeComment(id()), "(code comment)"),
            (LinkTarget::Review(id()), "(review)"),
            (LinkTarget::Files, "(files)"),
            (LinkTarget::File("ee9a5228".into()), "(file)"),
            (
                LinkTarget::Commit("809ed391ac23c075a5859476c0593c63feeb0bca".into()),
                "(commit 809ed39)",
            ),
            (LinkTarget::Commit("809ed39".into()), "(commit 809ed39)"),
            (LinkTarget::Commits, "(commits)"),
        ] {
            assert_eq!(target_words(&target), words, "{target:?}");
        }
    }

    #[test]
    fn an_at_suggests_by_reference_then_by_title_what_is_not_done_first() {
        let (one, two, three, four, five) = (
            key("acme/widget", 1),
            key("acme/widget", 2),
            key("acme/gadget", 3),
            key("acme/gadget", 4),
            key("acme/gadget", 5),
        );
        let items = [
            (&one, "acme/widget#1 fix the gadget", Group::Done),
            (&two, "acme/widget#2 add a cache", Group::Later),
            (&three, "acme/gadget#3 read pages", Group::Later),
            (&four, "acme/gadget#4 more", Group::Done),
            (&five, "acme/gadget#5 needs me", Group::NeedsMe),
        ];
        assert_eq!(
            suggest("Gadget", items.iter().copied()),
            [five.clone(), three.clone(), four.clone(), one.clone()]
        );
        assert_eq!(suggest("cache", items.iter().copied()), std::slice::from_ref(&two));
        assert_eq!(
            suggest("", items.iter().copied()),
            [five.clone(), two.clone(), three.clone()],
            "nothing typed: what is not done"
        );
        assert_eq!(suggest("nothing", items.iter().copied()), Vec::<ItemKey>::new());
    }

    #[test]
    fn sorted_by_the_agent_an_at_suggests_what_needs_you_then_what_is_worth_knowing_then_what_is_dismissed() {
        let (one, two, three, four) = (
            key("acme/widget", 1),
            key("acme/widget", 2),
            key("acme/widget", 3),
            key("acme/widget", 4),
        );
        let items = [
            (&one, "acme/widget#1 dismissed", Group::Dismissed),
            (&two, "acme/widget#2 for your information", Group::Later),
            (&three, "acme/widget#3 done", Group::Done),
            (&four, "acme/widget#4 needs you", Group::NeedsMe),
        ];
        assert_eq!(
            suggest("acme", items.iter().copied()),
            [four.clone(), two.clone(), one.clone(), three.clone()]
        );
        assert_eq!(
            suggest("", items.iter().copied()),
            [four, two, one],
            "nothing typed: not done"
        );
    }

    #[test]
    fn an_at_suggests_a_bounded_number() {
        let keys: Vec<ItemKey> = (0..100).map(|number| key("acme/widget", number)).collect();
        let items: Vec<(&ItemKey, String)> = keys
            .iter()
            .map(|key| (key, format!("{} change", gargouille_source::plain_reference(key))))
            .collect();
        let suggested = suggest(
            "acme",
            items.iter().map(|(key, search)| (*key, search.as_str(), Group::Later)),
        );
        assert_eq!(suggested, keys[..SUGGESTED]);
    }
}
