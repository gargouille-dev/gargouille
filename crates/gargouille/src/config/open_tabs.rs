//! The open tabs as `ui.toml` keeps them: what each shows and which one was in front, in order.
//! A new session not started yet (a draft) is not kept: nothing of it is stored.

use gargouille_engine::ViewId;
use gargouille_model::ItemKey;
use gargouille_model::agent::SessionKey;
use serde::{Deserialize, Serialize};

/// What a tab shows, to find it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// An item, with its conversation.
    Item(ItemKey),
    /// A session.
    Session(SessionKey),
    /// A view of items.
    View(ViewId),
    /// The review of a pull or merge request.
    Review(ItemKey),
}

/// The tabs open, in order, and the one in front.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenTabs {
    /// What each shows, in order.
    pub tabs: Vec<Opened>,
    /// Where the one in front is among them.
    pub active: Option<usize>,
}

/// A tab as written in `ui.toml`: a `[[tabs]]` table.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Written {
    #[serde(flatten)]
    shows: Shows,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    active: bool,
}

/// What a tab shows, as written: its `kind`, then what names it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Shows {
    Item {
        item: ItemKey,
    },
    Session {
        session: i64,
    },
    Review {
        item: ItemKey,
    },
    ReviewRequests,
    Authored,
    Assigned,
    List {
        feed: String,
    },
    Board {
        feed: String,
    },
    View {
        view: i64,
    },
    /// A page of the settings, a tab before they had a dialog of their own: read to be left out
    /// without a word, never written.
    #[serde(alias = "connection", alias = "agent")]
    Settings,
}

impl From<&Opened> for Shows {
    fn from(opened: &Opened) -> Self {
        match opened {
            Opened::Item(item) => Self::Item { item: item.clone() },
            Opened::Session(session) => Self::Session { session: session.0 },
            Opened::Review(item) => Self::Review { item: item.clone() },
            Opened::View(ViewId::ReviewRequests) => Self::ReviewRequests,
            Opened::View(ViewId::Authored) => Self::Authored,
            Opened::View(ViewId::Assigned) => Self::Assigned,
            Opened::View(ViewId::List(feed)) => Self::List { feed: feed.clone() },
            Opened::View(ViewId::Board(feed)) => Self::Board { feed: feed.clone() },
            Opened::View(ViewId::Saved(view)) => Self::View { view: *view },
        }
    }
}

impl Shows {
    /// What it shows; nothing for what is no longer a tab.
    fn opened(self) -> Option<Opened> {
        Some(match self {
            Self::Item { item } => Opened::Item(item),
            Self::Session { session } => Opened::Session(SessionKey(session)),
            Self::Review { item } => Opened::Review(item),
            Self::ReviewRequests => Opened::View(ViewId::ReviewRequests),
            Self::Authored => Opened::View(ViewId::Authored),
            Self::Assigned => Opened::View(ViewId::Assigned),
            Self::List { feed } => Opened::View(ViewId::List(feed)),
            Self::Board { feed } => Opened::View(ViewId::Board(feed)),
            Self::View { view } => Opened::View(ViewId::Saved(view)),
            Self::Settings => return None,
        })
    }
}

impl OpenTabs {
    /// Reads the `[[tabs]]` tables of `ui.toml`. One this build does not understand is left out,
    /// the others kept, and a warning says why; so is one listed twice. One that is no longer a
    /// tab is left out without a warning; in front, its place goes to its neighbour, as closing
    /// it does.
    pub(crate) fn read(written: Vec<toml::Value>) -> (Self, Vec<String>) {
        let (mut open, mut warnings) = (Self::default(), Vec::new());
        for table in written {
            let tab = match table.try_into::<Written>() {
                Ok(tab) => tab,
                Err(why) => {
                    warnings.push(format!("ui.toml: a tab is left out: {}", why.to_string().trim_end()));
                    continue;
                }
            };
            let next = open.tabs.len();
            let at = match tab.shows.opened() {
                None => next,
                Some(opened) => {
                    if let Some(kept) = open.tabs.iter().position(|kept| *kept == opened) {
                        warnings.push("ui.toml: a tab is listed twice, once is kept".to_owned());
                        kept
                    } else {
                        open.tabs.push(opened);
                        next
                    }
                }
            };
            if tab.active {
                open.active = Some(at);
            }
        }
        // The last one, when what was in front is left out with nothing after it.
        open.active = open
            .active
            .and_then(|active| Some(active.min(open.tabs.len().checked_sub(1)?)));
        (open, warnings)
    }

    /// The `[[tabs]]` tables that say these tabs.
    pub(crate) fn written(&self) -> Vec<Written> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(index, opened)| Written {
                shows: opened.into(),
                active: self.active == Some(index),
            })
            .collect()
    }
}
