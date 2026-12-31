//! Where a new session works, chosen under its composer (a new session's draft, #693; an item's
//! start, #823), before anything exists:
//! a scratch folder (the default), one of the clones on this machine, or a repository a
//! connection lists that is not cloned yet; and, in a repository, a new worktree of the clone
//! (the default) or the clone itself ("Local"). The places come from the bridge
//! ([`RepositoryChoices`]); they are found by name ([`found`]): the scratch folder and the clones
//! with nothing typed, the clones then the repositories to clone once something is.
//!
//! Nothing is made while the user chooses: the first message starts the session where they chose
//! ([`work_in`]). A repository not cloned yet is cloned then, where the user keeps their clones
//! ([`Engine::start_with_message`]), its new worktree from its default branch.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::agent::{LocalClone, RepositoryChoice, Workplace, WorktreeAt, WorktreeRequest};
use gargouille_model::{ItemKey, ItemRef, SourceIdentity};
use gargouille_ui::{
    ConversationStart, Cut, DocumentHead, Empty, IconName, Menu, MenuItem, SearchList, SearchListEvent,
    SearchListLabels, SearchListRow, SearchListSection, SearchListState, SessionSetting, SourceMark,
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, EventEmitter, SharedString, Subscription, Task, Window};

use super::folders::SessionFolders;
use crate::state::{Bridge, ChoicesRead, RepositoryChoices};
use crate::text;

/// Where a new session works.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum Place {
    /// A new empty folder of its own, under the sessions' root.
    #[default]
    Scratch,
    /// A clone on this machine, as the repository its remote `at` is (a fork's `upstream`, when
    /// that is the one found).
    Cloned {
        /// The clone.
        clone: LocalClone,
        /// Which of its repositories it is taken as.
        at: usize,
    },
    /// A repository a connection lists, cloned when the session starts.
    NotCloned {
        /// The connection.
        connection: String,
        /// The repository: `acme/widget`.
        repository: String,
        /// Where it would be cloned.
        destination: PathBuf,
    },
}

impl Place {
    /// Its name, as the picker and its button say it: the repository (`acme/widget`) a clone
    /// is of, else its folder's name.
    pub(crate) fn name(&self) -> SharedString {
        match self {
            Self::Scratch => text("workplace.scratch"),
            Self::Cloned { clone, at } => clone.repositories.get(*at).map_or_else(
                || folder_name(&clone.path).into(),
                |found| found.repository.clone().into(),
            ),
            Self::NotCloned { repository, .. } => repository.clone().into(),
        }
    }

    /// The connection and the repository Gargouille's git reaches it as: a new worktree can be
    /// made of it. None for a scratch folder, or a clone of no connection's repository.
    pub(crate) fn in_git(&self) -> Option<(&str, &str)> {
        match self {
            Self::Scratch => None,
            Self::Cloned { clone, at } => clone
                .repositories
                .get(*at)
                .map(|found| (found.connection.as_str(), found.repository.as_str())),
            Self::NotCloned {
                connection, repository, ..
            } => Some((connection, repository)),
        }
    }
}

/// The name of the folder at `path`: a clone's, when none of its remotes is a connection's.
fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// How a session works in a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Checkout {
    /// A worktree of its own, from the repository's default branch, on a new branch: the clone
    /// untouched.
    #[default]
    NewWorktree,
    /// The clone itself, its branch and files as they are.
    Local,
    /// A worktree of its own at the head of the item's pull or merge request, on a new branch:
    /// offered in the item's own repository.
    ChangeHead,
}

/// What a session about an item starts with, of its repository: the connection, the repository,
/// and the item's pull or merge request when it is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ItemRepository {
    /// The connection Gargouille's git reaches it through.
    pub(crate) connection: String,
    /// The repository: `acme/widget`.
    pub(crate) repository: String,
    /// The pull or merge request's number, when the item is one.
    pub(crate) change: Option<u64>,
}

impl ItemRepository {
    /// The item's change, when `place` is its repository: a worktree at its head is offered.
    pub(crate) fn change_in(&self, place: &Place) -> Option<u64> {
        let (connection, repository) = place.in_git()?;
        (connection == self.connection && repository.eq_ignore_ascii_case(&self.repository))
            .then_some(self.change)
            .flatten()
    }
}

/// Where a session about `item` starts until the user says, among `choices`: its clone on this
/// machine (the user's first, as listed), else its repository to clone; none when not listed
/// (its destination is then asked of the engine).
pub(crate) fn preselected(choices: &[RepositoryChoice], item: &ItemRepository) -> Option<Place> {
    let same = |connection: &str, repository: &str| {
        connection == item.connection && repository.eq_ignore_ascii_case(&item.repository)
    };
    choices.iter().find_map(|choice| match choice {
        RepositoryChoice::Cloned(clone) => clone
            .repositories
            .iter()
            .position(|found| same(&found.connection, &found.repository))
            .map(|at| Place::Cloned {
                clone: clone.clone(),
                at,
            }),
        RepositoryChoice::NotCloned {
            connection,
            repository,
            destination,
        } if same(connection, &repository.path) => Some(Place::NotCloned {
            connection: connection.clone(),
            repository: repository.path.clone(),
            destination: destination.clone(),
        }),
        RepositoryChoice::NotCloned { .. } => None,
    })
}

/// How a session in `place` works, the user having chosen `checkout`: none for a scratch folder,
/// always the clone itself for a clone of no connection's repository (no worktree can be made
/// of it); at a pull or merge request's head only in its own repository (`change`), a new
/// worktree elsewhere.
pub(crate) fn checkout_in(place: &Place, checkout: Checkout, change: Option<u64>) -> Option<Checkout> {
    match place {
        Place::Scratch => None,
        place if place.in_git().is_none() => Some(Checkout::Local),
        _ if checkout == Checkout::ChangeHead && change.is_none() => Some(Checkout::NewWorktree),
        _ => Some(checkout),
    }
}

/// Whether a new worktree can be made of `place`: a clone or a repository Gargouille's git
/// reaches through a connection.
pub(crate) fn worktree_possible(place: &Place) -> bool {
    place.in_git().is_some()
}

/// The places found for `query` among `choices`, by name only, whatever its case: with nothing
/// typed, the scratch folder then every clone; once something is, the clones then the
/// repositories to clone that match. A clone is found by any of its repositories (a fork by its
/// `upstream` too), and taken as the one found; else by its folder's name.
pub(crate) fn found(choices: &[RepositoryChoice], query: &str) -> Vec<Place> {
    let query = query.trim().to_lowercase();
    let matches = |name: &str| name.to_lowercase().contains(&query);
    let matching: Vec<Place> = choices
        .iter()
        .filter_map(|choice| match choice {
            RepositoryChoice::Cloned(clone) if query.is_empty() => Some(Place::Cloned {
                clone: clone.clone(),
                at: 0,
            }),
            RepositoryChoice::Cloned(clone) => {
                let at = clone
                    .repositories
                    .iter()
                    .position(|found| matches(&found.repository))
                    .or_else(|| matches(&folder_name(&clone.path)).then_some(0))?;
                Some(Place::Cloned {
                    clone: clone.clone(),
                    at,
                })
            }
            RepositoryChoice::NotCloned {
                connection,
                repository,
                destination,
            } if !query.is_empty() && matches(&repository.path) => Some(Place::NotCloned {
                connection: connection.clone(),
                repository: repository.path.clone(),
                destination: destination.clone(),
            }),
            RepositoryChoice::NotCloned { .. } => None,
        })
        .collect();
    let scratch = query.is_empty().then_some(Place::Scratch);
    scratch.into_iter().chain(matching).collect()
}

/// Where a session in `place` worked as `checkout` says starts: a new folder under `root` for a
/// scratch folder; in a clone of a connection's repository, a new worktree from its default
/// branch, or the clone itself (in git all the same: its changes are followed and pushed); in a
/// clone of no connection's repository, its folder; a repository not cloned, once cloned.
pub(crate) fn work_in(place: &Place, checkout: Checkout, change: Option<u64>, root: PathBuf) -> Workplace {
    let at = match (checkout_in(place, checkout, change), change) {
        (Some(Checkout::Local), _) => WorktreeAt::Clone,
        (Some(Checkout::ChangeHead), Some(number)) => WorktreeAt::Change(number),
        _ => WorktreeAt::DefaultBranch,
    };
    match place {
        Place::Scratch => Workplace::NewFolderIn(root),
        Place::Cloned { clone, .. } => match place.in_git() {
            Some((connection, repository)) => Workplace::Worktree {
                clone: clone.path.clone(),
                request: WorktreeRequest {
                    connection: connection.to_owned(),
                    repository: repository.to_owned(),
                    at,
                },
            },
            None => Workplace::Folder(clone.path.clone()),
        },
        Place::NotCloned {
            connection, repository, ..
        } => Workplace::ToClone {
            request: WorktreeRequest {
                connection: connection.clone(),
                repository: repository.clone(),
                at,
            },
        },
    }
}

/// `path` as the picker shows it: from `~` when in the user's `home`.
pub(crate) fn shown_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

/// Where `query` is in `name`, whatever its case.
fn matches(name: &str, query: &str) -> Vec<Range<usize>> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || name.to_lowercase().len() != name.len() {
        return Vec::new();
    }
    name.to_lowercase()
        .match_indices(&query)
        .map(|(at, found)| at..at + found.len())
        .collect()
}

/// What the picker needs to show its places: where the user's home is, each connection's
/// source, what to say of them.
pub(crate) struct Shown<'a> {
    /// The user's home, for `~`.
    pub(crate) home: Option<&'a Path>,
    /// The source of a connection, for its mark.
    pub(crate) source: &'a dyn Fn(&str) -> Option<SourceIdentity>,
    /// What to say instead of the count: why its item's repository is not offered.
    pub(crate) note: Option<SharedString>,
}

/// One place, as its row shows it: owned, drawn each time the list is.
#[derive(Debug, Clone)]
struct PlaceRow {
    title: SharedString,
    matches: Vec<Range<usize>>,
    prefix: Option<SharedString>,
    detail: SharedString,
    icon: Option<IconName>,
    source: Option<SourceIdentity>,
    label: SharedString,
    checked: bool,
}

impl PlaceRow {
    fn row(&self, at: usize) -> SearchListRow {
        let mut row = SearchListRow::new(self.title.clone())
            .title_matches(self.matches.clone())
            .detail(self.detail.clone())
            .detail_cut(Cut::Middle)
            .inline()
            .checked(self.checked)
            .label(self.label.clone());
        if let Some(prefix) = &self.prefix {
            row = row.prefix(prefix.clone());
        }
        if let Some(icon) = self.icon {
            row = row.icon(icon);
        }
        if let Some(source) = self.source {
            let id = SharedString::from(format!("workplace-mark-{at}"));
            row = row.media(move |_, _| SourceMark::new(id.clone(), source));
        }
        row
    }
}

/// The row of `place`, `current` the one chosen, `query` what is typed.
fn place_row(place: &Place, current: bool, query: &str, shown: &Shown<'_>) -> PlaceRow {
    let name = place.name();
    let (detail, icon, source, prefix, label) = match place {
        Place::Scratch => (
            text("workplace.scratch.detail"),
            Some(IconName::Folder),
            None,
            None,
            text("workplace.scratch.label"),
        ),
        Place::Cloned { clone, .. } => {
            let path: SharedString = shown_path(&clone.path, shown.home).into();
            let source = place.in_git().and_then(|(connection, _)| (shown.source)(connection));
            let icon = source.is_none().then_some(IconName::FolderGit2);
            let label = rust_i18n::t!("workplace.row.in", name = name, path = path)
                .into_owned()
                .into();
            (path, icon, source, None, label)
        }
        Place::NotCloned {
            connection,
            destination,
            ..
        } => {
            let path: SharedString = shown_path(destination, shown.home).into();
            let source = (shown.source)(connection);
            let icon = source.is_none().then_some(IconName::Download);
            let label = rust_i18n::t!("workplace.row.clone", name = name, path = path)
                .into_owned()
                .into();
            (path, icon, source, Some(text("workplace.clone")), label)
        }
    };
    let label = if current {
        rust_i18n::t!("workplace.current", place = label).into_owned().into()
    } else {
        label
    };
    PlaceRow {
        matches: matches(&name, query),
        title: name,
        prefix,
        detail,
        icon,
        source,
        label,
        checked: current,
    }
}

/// Whether to say that no clone matches `query`: only once the clones are read, none of them among
/// the `places` found.
fn no_clone_matches(read: &ChoicesRead, places: &[Place], query: &str) -> bool {
    matches!(read, ChoicesRead::Read(_))
        && !query.is_empty()
        && !places.iter().any(|place| matches!(place, Place::Cloned { .. }))
}

/// The setting `id` of where the session works, `current` shown, its places found by typing in
/// `list`: `places` (as [`found`] for `query`), or what the choices' read says.
pub(crate) fn place_setting(
    id: &'static str,
    current: &Place,
    list: &gpui_kit::Entity<SearchListState>,
    (places, query): (&[Place], &str),
    read: &ChoicesRead,
    retry: impl Fn(&mut Window, &mut App) + 'static,
    shown: &Shown<'_>,
) -> SessionSetting {
    let rows: Vec<PlaceRow> = places
        .iter()
        .map(|place| place_row(place, place == current, query, shown))
        .collect();
    let icon = match current {
        Place::Scratch => IconName::Folder,
        Place::Cloned { .. } => IconName::FolderGit2,
        Place::NotCloned { .. } => IconName::Download,
    };
    let query: SharedString = query.trim().to_owned().into();
    let nothing = no_clone_matches(read, places, &query);
    // What is not cloned shows once something is typed: the hint says so.
    let hint = text(if query.is_empty() {
        "workplace.hint.empty"
    } else {
        "workplace.hint"
    });
    let (waiting, problem) = match read {
        ChoicesRead::Reading => (true, None),
        ChoicesRead::Read(_) => (false, None),
        ChoicesRead::Failed(why) => (false, Some(why.clone())),
    };
    let status: SharedString = match &shown.note {
        Some(note) => note.clone(),
        // Not counted before they are read.
        None if waiting => SharedString::default(),
        None => rust_i18n::t!("workplace.count", count = rows.len()).into_owned().into(),
    };
    let (list, retry) = (list.clone(), Rc::new(retry));
    SessionSetting::new(id, text("workplace.setting"), icon, current.name()).search(&list.clone(), move |_, _| {
        let labels = SearchListLabels {
            field: text("workplace.field"),
            results: text("workplace.setting"),
            position: Rc::new(|at, count| {
                rust_i18n::t!("workplace.position", at = at, count = count)
                    .into_owned()
                    .into()
            }),
        };
        let mut search = SearchList::new("workplace-places", &list, labels)
            .status(status.clone())
            .hint(hint.clone())
            .rows(rows.iter().enumerate().map(|(at, row)| row.row(at)));
        if waiting {
            search = search.section(SearchListSection::new("workplace-reading").waiting(text("workplace.reading"), 3));
        }
        if let Some(problem) = &problem {
            let retry = Rc::clone(&retry);
            search = search.section(SearchListSection::new("workplace-problem").problem(
                problem.clone(),
                text("workplace.retry"),
                move |window, cx| retry(window, cx),
            ));
        }
        // Said over what is left (repositories to clone) when no clone matches what is typed.
        if !nothing {
            return search;
        }
        let query = query.clone();
        search.empty(move |_, _| {
            Empty::new(
                "workplace-nothing",
                IconName::Search,
                rust_i18n::t!("workplace.nothing", query = query).into_owned(),
            )
        })
    })
}

/// The setting `id` of how the session works in a repository, `checkout` shown, each choice
/// given to `choose`; a new worktree not offered (`worktree_possible` false) for a clone of no
/// connection's repository.
pub(crate) fn checkout_setting(
    id: &'static str,
    checkout: Checkout,
    worktree_possible: bool,
    change: Option<u64>,
    choose: impl Fn(Checkout, &mut Window, &mut App) + 'static,
) -> SessionSetting {
    let (icon, value) = checkout_shown(checkout, change);
    let choose = Rc::new(choose);
    SessionSetting::new(id, text("workplace.worktree"), icon, value).menu(move |_, _| {
        checkout_options(checkout, worktree_possible, change)
            .into_iter()
            .fold(Menu::new(), |menu, option| {
                let choose = Rc::clone(&choose);
                let chosen = option.checkout;
                menu.item(
                    MenuItem::new(option.label)
                        .description(option.description)
                        .icon(option.icon)
                        .checked(option.checked)
                        .disabled(option.disabled)
                        .on_click(move |_, window, cx| choose(chosen, window, cx)),
                )
            })
    })
}

/// One option of the worktree setting's menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckoutOption {
    /// What choosing it sets.
    pub(crate) checkout: Checkout,
    /// Its name: the reason in it too when it can't be chosen (#706: its description isn't heard
    /// and the arrows skip it).
    pub(crate) label: SharedString,
    /// What it does, on a second line.
    pub(crate) description: SharedString,
    /// Its icon: the one its setting shows when it is chosen ([`checkout_shown`]).
    pub(crate) icon: IconName,
    /// The one chosen.
    pub(crate) checked: bool,
    /// Not to be chosen: a new worktree of a clone of no connection's repository.
    pub(crate) disabled: bool,
}

/// The worktree setting's options, `checkout` the one chosen: at the head of the item's
/// `change` (in its repository), a new worktree (`worktree_possible` false: offered, not to be
/// chosen), or the clone itself.
pub(crate) fn checkout_options(
    checkout: Checkout,
    worktree_possible: bool,
    change: Option<u64>,
) -> Vec<CheckoutOption> {
    // Its icon and its name as its setting shows them, unless `label` says why it can't be chosen.
    let option = |chosen: Checkout, label: Option<SharedString>, description: &str, disabled: bool| {
        let (icon, shown) = checkout_shown(chosen, change);
        CheckoutOption {
            checkout: chosen,
            label: label.unwrap_or(shown),
            description: text(description),
            icon,
            checked: checkout == chosen,
            disabled,
        }
    };
    let at_change = change.map(|_| option(Checkout::ChangeHead, None, "workplace.worktree.change.detail", false));
    let new = if worktree_possible {
        option(Checkout::NewWorktree, None, "workplace.worktree.new.detail", false)
    } else {
        option(
            Checkout::NewWorktree,
            Some(text("workplace.worktree.new.impossible")),
            "workplace.worktree.new.impossible.detail",
            true,
        )
    };
    let local = option(Checkout::Local, None, "workplace.worktree.local.detail", false);
    at_change.into_iter().chain([new, local]).collect()
}

/// How `checkout` shows (on its setting, in a head): its icon and its words, "At #N" at the
/// head of the item's `change`.
pub(crate) fn checkout_shown(checkout: Checkout, change: Option<u64>) -> (IconName, SharedString) {
    match (checkout, change) {
        (Checkout::ChangeHead, Some(number)) => (
            IconName::GitPullRequest,
            rust_i18n::t!("workplace.worktree.change", number = number)
                .into_owned()
                .into(),
        ),
        (Checkout::NewWorktree | Checkout::ChangeHead, _) => (IconName::GitBranchPlus, text("workplace.worktree.new")),
        (Checkout::Local, _) => (IconName::GitBranch, text("workplace.worktree.local")),
    }
}

/// What a session not started yet knows of the repository of the item it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemAbout {
    /// No repository to work in: about no item (a new session's draft), or an item of none
    /// Gargouille's git reaches (a ticket, a connection without git).
    Nothing,
    /// About an item not read yet: its connection, so its repository, is not known.
    Unread,
    /// About an item of this repository.
    Repository(ItemRepository),
}

/// What item `key`, read through `connection` (`None`: not read yet), gives a session about it
/// to work in: its repository when `reaches` says Gargouille's git reaches its connection's.
pub(crate) fn item_about(key: &ItemKey, connection: Option<&str>, reaches: impl Fn(&str) -> bool) -> ItemAbout {
    let Some(connection) = connection else {
        return ItemAbout::Unread;
    };
    let change = match key.item() {
        ItemRef::Change(number) => Some(*number),
        ItemRef::Issue(_) | ItemRef::Stack(_) => None,
        ItemRef::Ticket(_) => return ItemAbout::Nothing,
    };
    if !reaches(connection) {
        return ItemAbout::Nothing;
    }
    ItemAbout::Repository(ItemRepository {
        connection: connection.to_owned(),
        repository: key.path().to_owned(),
        change,
    })
}

/// Where a session not started yet will run, as decided so far: the place and how, what is
/// known of the item it is about, whether the user chose, whether it holds (its session
/// starting). No entity, no window: what [`WhereItRuns`] decides with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decided {
    place: Place,
    checkout: Checkout,
    about: ItemAbout,
    /// Where it runs is known: nothing to look for, or the item's repository found.
    known: bool,
    /// The user chose where: what is read of the item after changes nothing.
    chose: bool,
    /// Its session starts: nothing changes.
    held: bool,
    /// Why it runs in a scratch folder when its item's repository was looked for.
    note: Option<SharedString>,
}

impl Decided {
    /// About `about`: a scratch folder until its repository, if any, is found.
    pub(crate) fn new(about: ItemAbout) -> Self {
        let mut decided = Self {
            place: Place::Scratch,
            checkout: Checkout::default(),
            about: ItemAbout::Nothing,
            known: true,
            chose: false,
            held: false,
            note: None,
        };
        decided.about(about);
        decided
    }

    /// What is now known of the item: its repository is to be found (true) unless the user
    /// chose, the session starts, or nothing changed.
    pub(crate) fn about(&mut self, about: ItemAbout) -> bool {
        // Held (its session starting), what is known holds; what a first message waits for
        // (its item read, its repository found) still comes.
        if (self.held && self.known) || self.chose || self.about == about {
            return false;
        }
        self.known = matches!(about, ItemAbout::Nothing);
        self.place = Place::Scratch;
        self.note = None;
        self.checkout = match &about {
            ItemAbout::Repository(item) if item.change.is_some() => Checkout::ChangeHead,
            _ => Checkout::default(),
        };
        self.about = about;
        !self.known
    }

    /// The item's repository, found among `choices` (`None`: not read yet): preselected. Not
    /// listed, it is the one to ask the engine where it would be cloned.
    pub(crate) fn preselect(&mut self, choices: Option<&[RepositoryChoice]>) -> Option<ItemRepository> {
        let ItemAbout::Repository(item) = &self.about else {
            return None;
        };
        if self.known || self.chose {
            return None;
        }
        let choices = choices?;
        match preselected(choices, item) {
            Some(place) => {
                self.place = place;
                self.known = true;
                None
            }
            None => Some(item.clone()),
        }
    }

    /// Where `item`'s repository would be cloned, as the engine said: preselected, unless the
    /// user chose meanwhile; why not, said where the places are.
    pub(crate) fn resolved(&mut self, item: ItemRepository, destination: Result<PathBuf, SharedString>) {
        if self.known || self.chose || self.about != ItemAbout::Repository(item.clone()) {
            return;
        }
        self.known = true;
        match destination {
            Ok(destination) => {
                self.place = Place::NotCloned {
                    connection: item.connection,
                    repository: item.repository,
                    destination,
                };
            }
            Err(why) => self.note = Some(why),
        }
    }

    /// The user chose `place`: unless the session starts.
    pub(crate) fn choose_place(&mut self, place: Place) -> bool {
        if self.held {
            return false;
        }
        self.place = place;
        self.known = true;
        self.chose = true;
        self.note = None;
        true
    }

    /// The user chose `checkout`: unless the session starts.
    pub(crate) fn choose_checkout(&mut self, checkout: Checkout) -> bool {
        if self.held {
            return false;
        }
        self.checkout = checkout;
        true
    }

    /// Holds while its session starts.
    pub(crate) fn hold(&mut self, held: bool) {
        self.held = held;
    }

    /// The item's change, where it runs now: a worktree at its head is offered.
    pub(crate) fn change(&self) -> Option<u64> {
        match &self.about {
            ItemAbout::Repository(item) => item.change_in(&self.place),
            ItemAbout::Nothing | ItemAbout::Unread => None,
        }
    }

    /// How it works where it runs, as shown.
    pub(crate) fn checkout(&self) -> Option<Checkout> {
        checkout_in(&self.place, self.checkout, self.change())
    }

    /// Where the session starts: under `root` for a scratch folder ([`work_in`]).
    pub(crate) fn work_in(&self, root: PathBuf) -> Workplace {
        work_in(&self.place, self.checkout, self.change(), root)
    }

    /// Where the session will likely start, while its item's repository is looked for: in it, once
    /// cloned if it must be. Known, or not even which repository: `None`.
    pub(crate) fn foreseen(&self) -> Option<Workplace> {
        let ItemAbout::Repository(item) = &self.about else {
            return None;
        };
        (!self.known).then(|| {
            let place = Place::NotCloned {
                connection: item.connection.clone(),
                repository: item.repository.clone(),
                destination: PathBuf::new(),
            };
            work_in(&place, self.checkout, item.change, PathBuf::new())
        })
    }

    /// The repository looked for, while it is: said while a first message waits for it.
    pub(crate) fn looking_for(&self) -> Option<&str> {
        match &self.about {
            ItemAbout::Repository(item) if !self.known => Some(&item.repository),
            _ => None,
        }
    }

    /// The places to show for `found`, what is typed being `query`: the current one in place of
    /// its clone's row (a fork taken as its upstream), and, with nothing typed, a repository to
    /// clone that is current, last.
    pub(crate) fn with_current(&self, mut places: Vec<Place>, query: &str) -> Vec<Place> {
        if let Place::Cloned { clone: current, .. } = &self.place {
            for place in &mut places {
                if matches!(place, Place::Cloned { clone, .. } if clone.path == current.path) {
                    place.clone_from(&self.place);
                }
            }
        }
        if matches!(self.place, Place::NotCloned { .. }) && !places.contains(&self.place) && query.trim().is_empty() {
            places.push(self.place.clone());
        }
        places
    }
}

/// Where a session not started yet will run, chosen under its composer: the place (a scratch
/// folder until the user, or the item it is about, says another) and how it works there. One
/// for a new session's draft, one for an item's start: both draw it ([`WhereItRuns::settings`])
/// and start the session where it says ([`WhereItRuns::work_in`]). Its choices hold while the
/// session starts ([`WhereItRuns::hold`]). What it decides is [`Decided`]'s.
pub struct WhereItRuns {
    engine: Arc<Engine>,
    folders: SessionFolders,
    decided: Decided,
    /// The field its places are found in, and what is typed there.
    places: Entity<SearchListState>,
    query: SharedString,
    /// The places it can work in, as the bridge reads them.
    choices: Entity<RepositoryChoices>,
    /// Asking the engine where the item's repository would be cloned, when not listed.
    resolving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl std::fmt::Debug for WhereItRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WhereItRuns")
            .field("decided", &self.decided)
            .finish_non_exhaustive()
    }
}

impl WhereItRuns {
    /// About `about`: a scratch folder until the user says, or its item's repository once found
    /// (at its pull or merge request's head, when it is one).
    pub fn new(
        bridge: &Entity<Bridge>,
        folders: SessionFolders,
        about: ItemAbout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let engine = Arc::clone(bridge.read(cx).engine());
        let choices = bridge.update(cx, |bridge, cx| bridge.repository_choices(cx));
        let places = cx.new(|cx| SearchListState::new(text("workplace.placeholder"), window, cx));
        let subscriptions = vec![
            cx.subscribe(&places, |this, _, event: &SearchListEvent, cx| match event {
                SearchListEvent::Query(query) => {
                    this.query = query.clone();
                    cx.notify();
                }
                SearchListEvent::Confirm(at) => this.choose_place(*at, cx),
                SearchListEvent::Dismiss => {}
            }),
            cx.observe(&choices, |this, _, cx| {
                this.preselect(cx);
                cx.notify();
            }),
        ];
        let mut this = Self {
            engine,
            folders,
            decided: Decided::new(about),
            places,
            query: SharedString::default(),
            choices,
            resolving: None,
            _subscriptions: subscriptions,
        };
        this.preselect(cx);
        this
    }

    /// What is now known of its item (read since): its repository is looked for, unless the
    /// user chose or the session starts.
    pub fn about(&mut self, about: ItemAbout, cx: &mut Context<Self>) {
        if self.decided.about(about) {
            self.resolving = None;
            self.preselect(cx);
        }
        cx.notify();
    }

    /// Where it runs.
    #[must_use]
    pub fn place(&self) -> &Place {
        &self.decided.place
    }

    /// Whether where it runs is known: its item read and its repository found, or none to find.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.decided.known
    }

    /// The repository looked for, while it is.
    #[must_use]
    pub fn looking_for(&self) -> Option<&str> {
        self.decided.looking_for()
    }

    /// Nothing changes while `held`: the session starts where it said.
    pub fn hold(&mut self, held: bool, cx: &mut Context<Self>) {
        self.decided.hold(held);
        cx.notify();
    }

    /// Where the session starts: under `root` for a scratch folder ([`work_in`]).
    #[must_use]
    pub fn work_in(&self, root: PathBuf) -> Workplace {
        self.decided.work_in(root)
    }

    /// Where it will likely start, while that is looked for ([`Decided::foreseen`]).
    #[must_use]
    pub fn foreseen(&self) -> Option<Workplace> {
        self.decided.foreseen()
    }

    /// The item's repository, once the choices are read: its clone, else to clone (where, asked
    /// of the engine when no connection lists it).
    fn preselect(&mut self, cx: &mut Context<Self>) {
        let read = match self.choices.read(cx).read() {
            ChoicesRead::Reading => None,
            ChoicesRead::Read(choices) => Some(Arc::clone(choices)),
            ChoicesRead::Failed(_) => Some(Arc::from(Vec::new())),
        };
        let Some(item) = self.decided.preselect(read.as_deref()) else {
            return;
        };
        if self.resolving.is_some() {
            return;
        }
        let asked = self
            .engine
            .clone_destination(item.connection.clone(), item.repository.clone());
        self.resolving = Some(cx.spawn(async move |this, cx| {
            let destination = asked.await.map_err(|error| crate::state::explain_git(&error));
            let _ = this.update(cx, |this, cx| {
                this.resolving = None;
                this.decided.resolved(item, destination);
                cx.notify();
            });
        }));
    }

    /// The places found for what is typed in its picker, in its order, the current one as it is.
    fn found(&self, cx: &App) -> Vec<Place> {
        let places = match self.choices.read(cx).read() {
            ChoicesRead::Read(choices) => found(choices, &self.query),
            ChoicesRead::Reading | ChoicesRead::Failed(_) => found(&[], &self.query),
        };
        self.decided.with_current(places, &self.query)
    }

    /// Where it runs: the place at `at` among those found, chosen in its picker.
    fn choose_place(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(place) = self.found(cx).into_iter().nth(at) else {
            return;
        };
        if self.decided.choose_place(place) {
            cx.emit(Chose);
            cx.notify();
        }
    }

    /// How it works in a repository: `checkout`, chosen under its composer.
    fn choose_checkout(&mut self, checkout: Checkout, cx: &mut Context<Self>) {
        if self.decided.choose_checkout(checkout) {
            cx.emit(Chose);
            cx.notify();
        }
    }

    /// Says where it runs and how in `head`, after its agent: as a session's head will.
    #[must_use]
    pub fn head(&self, head: DocumentHead) -> DocumentHead {
        let place = &self.decided.place;
        let head = match place {
            Place::Scratch => head.part(IconName::Folder, place.name()),
            place => head.part(IconName::FolderGit2, place.name()),
        };
        match self.decided.checkout() {
            // As the session's head says it once started.
            Some(Checkout::Local) => head.part(IconName::GitBranch, text("session.details.in_clone")),
            Some(checkout) => {
                let (icon, said) = checkout_shown(checkout, self.decided.change());
                head.part(icon, said)
            }
            None => head,
        }
    }

    /// Adds to `start`, after its agent, where `this` runs (setting `ids.0`) and, in a
    /// repository, how (`ids.1`).
    pub fn settings(
        this: &Entity<Self>,
        start: ConversationStart,
        ids: (&'static str, &'static str),
        cx: &App,
    ) -> ConversationStart {
        let state = this.read(cx);
        let found = state.found(cx);
        let retrying = state.choices.clone();
        let source = |connection: &str| state.engine.connection_identity(connection);
        let shown = Shown {
            home: state.folders.home(),
            source: &source,
            note: state.decided.note.clone(),
        };
        let place = place_setting(
            ids.0,
            &state.decided.place,
            &state.places,
            (&found, &state.query),
            state.choices.read(cx).read(),
            move |_, cx| retrying.update(cx, |choices, cx| choices.refresh(cx)),
            &shown,
        );
        let start = start.setting(place);
        match state.decided.checkout() {
            Some(checkout) => {
                let this = this.downgrade();
                start.setting(checkout_setting(
                    ids.1,
                    checkout,
                    worktree_possible(&state.decided.place),
                    state.decided.change(),
                    move |chosen, _, cx| {
                        let _ = this.update(cx, |this, cx| this.choose_checkout(chosen, cx));
                    },
                ))
            }
            None => start,
        }
    }
}

/// The user chose where a session runs, or how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chose;

impl EventEmitter<Chose> for WhereItRuns {}

#[cfg(test)]
mod tests {
    use gargouille_model::agent::{ListedRepository, SourceRepository};

    use super::*;

    fn clone(path: &str, repository: Option<&str>) -> RepositoryChoice {
        RepositoryChoice::Cloned(LocalClone {
            path: PathBuf::from(path),
            repositories: repository
                .map(|repository| SourceRepository {
                    connection: "fake".into(),
                    repository: repository.into(),
                })
                .into_iter()
                .collect(),
            gargouille: false,
        })
    }

    fn not_cloned(repository: &str) -> RepositoryChoice {
        RepositoryChoice::NotCloned {
            connection: "fake".into(),
            repository: ListedRepository {
                path: repository.into(),
                default_branch: Some("main".into()),
            },
            destination: PathBuf::from("/src/github.com").join(repository),
        }
    }

    fn names(places: &[Place]) -> Vec<String> {
        places.iter().map(|place| place.name().to_string()).collect()
    }

    fn choices() -> Vec<RepositoryChoice> {
        vec![
            clone("/src/widget", Some("acme/widget")),
            clone("/src/notes", None),
            not_cloned("acme/gadget"),
            not_cloned("other/widgets"),
        ]
    }

    #[test]
    fn nothing_typed_finds_the_scratch_folder_then_every_clone_and_nothing_to_clone() {
        assert_eq!(
            names(&found(&choices(), "")),
            ["Scratch folder", "acme/widget", "notes"]
        );
        assert_eq!(
            names(&found(&choices(), "  ")),
            ["Scratch folder", "acme/widget", "notes"]
        );
        assert_eq!(names(&found(&[], "")), ["Scratch folder"]);
    }

    #[test]
    fn no_clone_matches_is_said_only_once_the_clones_are_read() {
        let read = ChoicesRead::Read(choices().into());
        let none = found(&choices(), "gadget");
        assert!(no_clone_matches(&read, &none, "gadget"), "one to clone, no clone");
        assert!(!no_clone_matches(&read, &found(&choices(), "widget"), "widget"));
        assert!(!no_clone_matches(&read, &found(&[], ""), ""), "nothing typed");
        assert!(!no_clone_matches(&ChoicesRead::Reading, &[], "gadget"), "not known yet");
        assert!(
            !no_clone_matches(&ChoicesRead::Failed("no git".into()), &[], "gadget"),
            "never known"
        );
    }

    #[test]
    fn typing_finds_the_clones_then_what_to_clone_by_name_whatever_its_case() {
        assert_eq!(names(&found(&choices(), "WIDGET")), ["acme/widget", "other/widgets"]);
        assert!(matches!(found(&choices(), "gadget")[..], [Place::NotCloned { .. }]));
        // By name only: not the folder a clone is in.
        assert_eq!(names(&found(&choices(), "src")), Vec::<String>::new());
        assert_eq!(names(&found(&choices(), "note")), ["notes"]);
    }

    #[test]
    fn a_fork_is_found_by_its_upstream_too_and_taken_as_the_one_found() {
        let fork = RepositoryChoice::Cloned(LocalClone {
            path: PathBuf::from("/src/widget"),
            repositories: ["me/widget", "acme/widget"]
                .into_iter()
                .map(|repository| SourceRepository {
                    connection: "fake".into(),
                    repository: repository.into(),
                })
                .collect(),
            gargouille: false,
        });
        let choices = [fork];
        assert_eq!(names(&found(&choices, "")), ["Scratch folder", "me/widget"]);
        let places = found(&choices, "acme/");
        assert_eq!(names(&places), ["acme/widget"]);
        let Workplace::Worktree { request, .. } =
            work_in(&places[0], Checkout::NewWorktree, None, PathBuf::from("/root"))
        else {
            panic!("in git");
        };
        assert_eq!(request.repository, "acme/widget", "the repository found, not origin's");
        // By its folder too.
        assert_eq!(names(&found(&choices, "WIDGET")), ["me/widget"]);
    }

    #[test]
    fn a_scratch_folder_starts_in_a_new_folder_under_the_root() {
        assert_eq!(
            work_in(&Place::Scratch, Checkout::NewWorktree, None, PathBuf::from("/root")),
            Workplace::NewFolderIn(PathBuf::from("/root"))
        );
        assert_eq!(checkout_in(&Place::Scratch, Checkout::Local, None), None);
    }

    #[test]
    fn a_clone_starts_in_a_new_worktree_from_the_default_branch_or_in_itself() {
        let places = found(&choices(), "acme/widget");
        let place = places.first().unwrap();
        let worktree = |at| Workplace::Worktree {
            clone: PathBuf::from("/src/widget"),
            request: WorktreeRequest {
                connection: "fake".into(),
                repository: "acme/widget".into(),
                at,
            },
        };
        assert_eq!(
            work_in(place, Checkout::NewWorktree, None, PathBuf::from("/root")),
            worktree(WorktreeAt::DefaultBranch)
        );
        assert_eq!(
            work_in(place, Checkout::Local, None, PathBuf::from("/root")),
            worktree(WorktreeAt::Clone)
        );
    }

    #[test]
    fn a_clone_of_no_connections_repository_starts_in_its_folder() {
        let places = found(&choices(), "notes");
        let place = places.first().unwrap();
        assert_eq!(checkout_in(place, Checkout::NewWorktree, None), Some(Checkout::Local));
        assert_eq!(
            work_in(place, Checkout::NewWorktree, None, PathBuf::from("/root")),
            Workplace::Folder(PathBuf::from("/src/notes"))
        );
    }

    #[test]
    fn a_repository_not_cloned_starts_once_cloned() {
        let places = found(&choices(), "gadget");
        assert_eq!(
            work_in(&places[0], Checkout::NewWorktree, None, PathBuf::from("/root")),
            Workplace::ToClone {
                request: WorktreeRequest {
                    connection: "fake".into(),
                    repository: "acme/gadget".into(),
                    at: WorktreeAt::DefaultBranch,
                },
            }
        );
        assert_eq!(
            work_in(&places[0], Checkout::Local, None, PathBuf::from("/root")),
            Workplace::ToClone {
                request: WorktreeRequest {
                    connection: "fake".into(),
                    repository: "acme/gadget".into(),
                    at: WorktreeAt::Clone,
                },
            }
        );
    }

    #[test]
    fn a_path_in_the_home_is_shown_from_the_tilde() {
        let home = Path::new("/home/me");
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            shown_path(&home.join("src").join("widget"), Some(home)),
            format!("~{sep}src{sep}widget")
        );
        assert_eq!(shown_path(home, Some(home)), "~");
        assert_eq!(shown_path(Path::new("/opt/widget"), Some(home)), "/opt/widget");
        assert_eq!(shown_path(Path::new("/opt/widget"), None), "/opt/widget");
    }

    #[test]
    fn what_is_typed_is_found_in_the_name() {
        let found: Vec<Range<usize>> = vec![Range { start: 5, end: 9 }];
        assert_eq!(matches("acme/Widget", "widg"), found);
        assert_eq!(matches("acme/widget", ""), Vec::<Range<usize>>::new());
    }

    fn item(change: Option<u64>) -> ItemRepository {
        ItemRepository {
            connection: "fake".into(),
            repository: "ACME/widget".into(),
            change,
        }
    }

    #[test]
    fn an_items_repository_is_preselected_its_clone_else_to_clone() {
        let preselected_name =
            |choices: &[RepositoryChoice]| preselected(choices, &item(None)).map(|place| place.name().to_string());
        assert_eq!(preselected_name(&choices()).as_deref(), Some("acme/widget"));
        assert!(matches!(
            preselected(&choices(), &item(None)),
            Some(Place::Cloned { .. })
        ));
        let to_clone = [not_cloned("acme/widget")];
        assert!(matches!(
            preselected(&to_clone, &item(None)),
            Some(Place::NotCloned { .. })
        ));
        assert_eq!(
            preselected(&[not_cloned("acme/gadget")], &item(None)),
            None,
            "not listed: asked"
        );
    }

    #[test]
    fn a_pull_requests_head_is_offered_in_its_own_repository_only() {
        let places = found(&choices(), "acme/widget");
        let own = &places[0];
        let change = item(Some(7)).change_in(own);
        assert_eq!(change, Some(7));
        assert_eq!(
            checkout_in(own, Checkout::ChangeHead, change),
            Some(Checkout::ChangeHead)
        );
        let Workplace::Worktree { request, .. } = work_in(own, Checkout::ChangeHead, change, PathBuf::from("/root"))
        else {
            panic!("in git");
        };
        assert_eq!(request.at, WorktreeAt::Change(7));
        // Elsewhere: a new worktree.
        let other = Place::NotCloned {
            connection: "fake".into(),
            repository: "acme/gadget".into(),
            destination: PathBuf::from("/src/gadget"),
        };
        assert_eq!(item(Some(7)).change_in(&other), None);
        assert_eq!(
            checkout_in(&other, Checkout::ChangeHead, None),
            Some(Checkout::NewWorktree)
        );
    }

    fn fork() -> RepositoryChoice {
        RepositoryChoice::Cloned(LocalClone {
            path: PathBuf::from("/src/widget"),
            repositories: ["me/widget", "acme/widget"]
                .into_iter()
                .map(|repository| SourceRepository {
                    connection: "fake".into(),
                    repository: repository.into(),
                })
                .collect(),
            gargouille: false,
        })
    }

    #[test]
    fn an_item_not_read_yet_is_not_where_it_runs_until_it_is() {
        let mut decided = Decided::new(ItemAbout::Unread);
        assert!(!decided.known, "not ready: a first message waits");
        assert_eq!(decided.preselect(Some(&choices())), None, "nothing to look for yet");
        assert!(
            decided.about(ItemAbout::Repository(item(Some(7)))),
            "its repository is looked for"
        );
        assert!(!decided.known);
        assert_eq!(decided.preselect(Some(&choices())), None);
        assert!(decided.known);
        assert_eq!(decided.place.name(), "acme/widget");
        assert_eq!(decided.checkout(), Some(Checkout::ChangeHead), "at its head");
        // An item of no repository, read: a scratch folder, known.
        let mut ticket = Decided::new(ItemAbout::Unread);
        ticket.about(ItemAbout::Nothing);
        assert!(ticket.known);
        assert_eq!(ticket.place, Place::Scratch);
    }

    #[test]
    fn a_late_read_leaves_the_users_pick_and_a_start_holds_everything() {
        let mut decided = Decided::new(ItemAbout::Unread);
        let notes = found(&choices(), "notes").remove(0);
        assert!(decided.choose_place(notes.clone()));
        assert!(!decided.about(ItemAbout::Repository(item(None))), "the user chose");
        assert_eq!(decided.place, notes);

        let mut held = Decided::new(ItemAbout::Repository(item(None)));
        held.preselect(Some(&choices()));
        let before = held.clone();
        held.hold(true);
        assert!(!held.choose_place(Place::Scratch));
        assert!(!held.choose_checkout(Checkout::Local));
        assert!(!held.about(ItemAbout::Nothing));
        held.hold(false);
        assert_eq!(held, before, "nothing changed while it started");
    }

    #[test]
    fn while_its_repository_is_looked_for_a_start_is_foreseen_in_it_to_clone() {
        assert_eq!(Decided::new(ItemAbout::Nothing).foreseen(), None);
        assert_eq!(Decided::new(ItemAbout::Unread).foreseen(), None, "which is not known");
        let mut decided = Decided::new(ItemAbout::Repository(item(Some(7))));
        assert_eq!(
            decided.foreseen(),
            Some(Workplace::ToClone {
                request: WorktreeRequest {
                    connection: "fake".into(),
                    repository: item(None).repository,
                    at: WorktreeAt::Change(7),
                },
            })
        );
        decided.preselect(Some(&choices()));
        assert_eq!(decided.foreseen(), None, "known");
    }

    #[test]
    fn a_repository_not_listed_is_to_clone_where_the_engine_says_or_says_why_not() {
        let mut decided = Decided::new(ItemAbout::Repository(item(None)));
        let asked = decided.preselect(Some(&[])).expect("asked of the engine");
        decided.resolved(asked.clone(), Ok(PathBuf::from("/src/github.com/acme/widget")));
        assert!(matches!(decided.place, Place::NotCloned { .. }));
        let mut failed = Decided::new(ItemAbout::Repository(item(None)));
        failed.preselect(Some(&[]));
        failed.resolved(asked, Err("not a repository".into()));
        assert!(failed.known);
        assert_eq!(failed.place, Place::Scratch);
        assert_eq!(
            failed.note.as_deref(),
            Some("not a repository"),
            "said where the places are"
        );
    }

    #[test]
    fn a_fork_taken_as_its_upstream_is_its_row_and_keeps_the_pull_requests_head() {
        let mut decided = Decided::new(ItemAbout::Repository(item(Some(7))));
        decided.preselect(Some(&[fork()]));
        assert_eq!(decided.place.name(), "acme/widget", "its upstream, the item's");
        let rows = decided.with_current(found(&[fork()], ""), "");
        assert_eq!(
            rows.iter().filter(|row| **row == decided.place).count(),
            1,
            "its row is the current one"
        );
        assert!(decided.choose_place(rows[1].clone()), "picked again");
        assert_eq!(decided.checkout(), Some(Checkout::ChangeHead), "still at its head");
    }

    #[test]
    fn an_items_repository_is_known_from_its_connection_when_git_reaches_it() {
        let pull = ItemKey::change("fake", "example.com", "acme/widget", 7);
        assert_eq!(item_about(&pull, None, |_| true), ItemAbout::Unread);
        assert_eq!(item_about(&pull, Some("fake"), |_| false), ItemAbout::Nothing);
        assert_eq!(
            item_about(&pull, Some("fake"), |_| true),
            ItemAbout::Repository(ItemRepository {
                connection: "fake".into(),
                repository: "acme/widget".into(),
                change: Some(7),
            })
        );
        let issue = ItemKey::issue("fake", "example.com", "acme/widget", 3);
        assert!(matches!(
            item_about(&issue, Some("fake"), |_| true),
            ItemAbout::Repository(ItemRepository { change: None, .. })
        ));
        let ticket = ItemKey::ticket("jira", "issues.example.com", "KEY-1");
        assert_eq!(item_about(&ticket, Some("jira"), |_| true), ItemAbout::Nothing);
    }

    #[test]
    fn each_worktree_option_has_the_icon_its_setting_shows() {
        let options = checkout_options(Checkout::ChangeHead, true, Some(7));
        let shown: Vec<_> = options
            .iter()
            .map(|option| (option.checkout, option.icon, option.checked, option.disabled))
            .collect();
        assert_eq!(
            shown,
            [
                (Checkout::ChangeHead, IconName::GitPullRequest, true, false),
                (Checkout::NewWorktree, IconName::GitBranchPlus, false, false),
                (Checkout::Local, IconName::GitBranch, false, false),
            ]
        );
        for option in &options {
            assert_eq!(
                option.icon,
                checkout_shown(option.checkout, Some(7)).0,
                "as its setting shows it"
            );
        }
        // No change, no worktree possible: no "At #N", a new worktree offered but not chosen.
        let options = checkout_options(Checkout::Local, false, None);
        let shown: Vec<_> = options
            .iter()
            .map(|option| (option.checkout, option.icon, option.checked, option.disabled))
            .collect();
        assert_eq!(
            shown,
            [
                (Checkout::NewWorktree, IconName::GitBranchPlus, false, true),
                (Checkout::Local, IconName::GitBranch, true, false),
            ]
        );
    }
}
