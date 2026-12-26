//! What pages the settings have: the sections, and under them one page per connection and per
//! agent; the settings of each; and the rows that show them in a tree.

use gargouille_ui::TreeRow;
use gpui_kit::{App, SharedString};

use super::components::host;
use super::setting::Setting;
use super::{Settings, appearance_page, notifications_page, pages};
use crate::text;

/// A section of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    /// The forges and trackers Gargouille reads, and their feeds.
    Connections,
    /// The endpoints serving models.
    Providers,
    /// The coding agents.
    Agents,
    /// How the window looks.
    Appearance,
    /// What Gargouille tells, and how.
    Notifications,
}

impl Section {
    /// Every section, in the tree's order.
    pub const ALL: [Self; 5] = [
        Self::Connections,
        Self::Providers,
        Self::Agents,
        Self::Appearance,
        Self::Notifications,
    ];

    /// Its id, in element ids and in the tree.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Connections => "connections",
            Self::Providers => "providers",
            Self::Agents => "agents",
            Self::Appearance => "appearance",
            Self::Notifications => "notifications",
        }
    }

    /// What it is called, in the tree and at the top of its page.
    fn name(self) -> SharedString {
        text(match self {
            Self::Connections => "settings.section.connections",
            Self::Providers => "settings.section.providers",
            Self::Agents => "settings.section.agents",
            Self::Appearance => "settings.section.appearance",
            Self::Notifications => "settings.section.notifications",
        })
    }
}

/// A page of the settings: a section, one connection or one agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsPage {
    /// A section's page.
    Section(Section),
    /// The connection with this id: its account and feeds.
    Connection(String),
    /// The agent with this id: how it reaches its model, what it supports.
    Agent(String),
}

/// Before a connection's id in its row's.
const CONNECTION: &str = "connection/";
/// Before an agent's id in its row's.
const AGENT: &str = "agent/";
/// Before a setting's id in its row's, its page's row after it.
const SETTING: &str = "setting/";

/// A page, and those under it in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Branch {
    pub(super) page: SettingsPage,
    pub(super) under: Vec<Branch>,
}

/// Where a row of the tree leads: a page, or one of its settings, by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) page: SettingsPage,
    pub(super) setting: Option<SharedString>,
}

impl Place {
    /// Where `row` leads; none for a row of something else.
    pub(super) fn of_row(row: &str) -> Option<Self> {
        let (setting, page) = match row.strip_prefix(SETTING) {
            // A setting's id has no separator; its page's row may.
            Some(rest) => {
                let (setting, page) = rest.split_once('/')?;
                (Some(setting.to_owned().into()), page)
            }
            None => (None, row),
        };
        Some(Self {
            page: SettingsPage::of_row(page)?,
            setting,
        })
    }
}

/// The id of the row of `setting`, of `page`.
pub(super) fn setting_row(page: &SettingsPage, setting: Setting) -> SharedString {
    format!("{SETTING}{}/{}", setting.id, page.row()).into()
}

impl SettingsPage {
    /// The section it belongs to.
    #[must_use]
    pub fn section(&self) -> Section {
        match self {
            Self::Section(section) => *section,
            Self::Connection(_) => Section::Connections,
            Self::Agent(_) => Section::Agents,
        }
    }

    /// The id of its row in the tree.
    #[must_use]
    pub fn row(&self) -> SharedString {
        match self {
            Self::Section(section) => section.id().into(),
            Self::Connection(id) => format!("{CONNECTION}{id}").into(),
            Self::Agent(id) => format!("{AGENT}{id}").into(),
        }
    }

    /// The page whose row is `row`; none for a row of something else.
    fn of_row(row: &str) -> Option<Self> {
        if let Some(id) = row.strip_prefix(CONNECTION) {
            return Some(Self::Connection(id.to_owned()));
        }
        if let Some(id) = row.strip_prefix(AGENT) {
            return Some(Self::Agent(id.to_owned()));
        }
        Section::ALL
            .into_iter()
            .find(|section| section.id() == row)
            .map(Self::Section)
    }
}

impl Settings {
    /// The name of `page`: the section's, the connection's host, or the agent's.
    #[must_use]
    pub fn page_name(&self, page: &SettingsPage, cx: &App) -> SharedString {
        match page {
            SettingsPage::Section(section) => section.name(),
            SettingsPage::Agent(id) => self
                .agents
                .read(cx)
                .get(id)
                .map_or_else(|| id.clone(), |agent| agent.name.clone())
                .into(),
            SettingsPage::Connection(id) => self
                .connections
                .read(cx)
                .get(id)
                .map_or_else(|| id.clone(), |connection| host(&connection.url))
                .into(),
        }
    }

    /// Whether `page` is of a connection no longer in `sources.toml`, or of an agent no longer
    /// configured; a file that cannot be read does not say.
    pub(super) fn gone(&self, page: &SettingsPage, cx: &App) -> bool {
        let (connections, agents) = (self.connections.read(cx), self.agents.read(cx));
        match page {
            SettingsPage::Section(_) => false,
            SettingsPage::Connection(id) => connections.unreadable().is_none() && connections.get(id).is_none(),
            SettingsPage::Agent(id) => agents.unreadable().is_none() && agents.get(id).is_none(),
        }
    }

    /// The pages, as the tree shows them: each section, with its connections or its agents under
    /// it.
    pub(super) fn pages(&self, cx: &App) -> Vec<Branch> {
        let leaf = |page| Branch {
            page,
            under: Vec::new(),
        };
        Section::ALL
            .into_iter()
            .map(|section| {
                let under = match section {
                    Section::Connections => self
                        .connections
                        .read(cx)
                        .all()
                        .iter()
                        .map(|connection| leaf(SettingsPage::Connection(connection.id.clone())))
                        .collect(),
                    Section::Agents => {
                        let agents = self.agents.read(cx).all().iter();
                        agents
                            .map(|agent| leaf(SettingsPage::Agent(agent.id.clone())))
                            .collect()
                    }
                    Section::Providers | Section::Appearance | Section::Notifications => Vec::new(),
                };
                Branch {
                    page: SettingsPage::Section(section),
                    under,
                }
            })
            .collect()
    }

    /// The settings `page` shows now, in its order.
    pub(super) fn settings_of(&self, page: &SettingsPage, cx: &App) -> Vec<Setting> {
        match page {
            SettingsPage::Section(Section::Connections) => Vec::new(),
            SettingsPage::Section(Section::Providers) => pages::providers_settings(self.providers.read(cx)),
            SettingsPage::Section(Section::Agents) => pages::AGENTS_SETTINGS.to_vec(),
            SettingsPage::Section(Section::Appearance) => appearance_page::SETTINGS.to_vec(),
            SettingsPage::Section(Section::Notifications) => notifications_page::SETTINGS.to_vec(),
            SettingsPage::Connection(id) => self.connections.read(cx).get(id).map_or_else(Vec::new, |connection| {
                pages::connection_settings(self.connections.read(cx), connection)
            }),
            SettingsPage::Agent(id) => pages::agent_settings(self.agents.read(cx), id),
        }
    }

    /// The row of `page`, alone: a connection that fails is marked, an agent not installed is
    /// quiet.
    pub(super) fn row(&self, page: &SettingsPage, cx: &App) -> TreeRow {
        let row = TreeRow::new(page.row(), self.page_name(page, cx));
        match page {
            SettingsPage::Section(_) => row,
            SettingsPage::Connection(id) => match self.connections.read(cx).problem(id, cx) {
                Some(problem) => row.mark(problem),
                None => row,
            },
            SettingsPage::Agent(id) if self.agents.read(cx).installed(id) => row,
            SettingsPage::Agent(_) => row.quiet(text("settings.agent.not_installed")),
        }
    }

    /// The rows of the tree: every page, each with those under it.
    pub(super) fn rows(&self, cx: &App) -> Vec<TreeRow> {
        fn rows(settings: &Settings, pages: &[Branch], cx: &App) -> Vec<TreeRow> {
            let row = |branch: &Branch| {
                settings
                    .row(&branch.page, cx)
                    .children(rows(settings, &branch.under, cx))
            };
            pages.iter().map(row).collect()
        }
        rows(self, &self.pages(cx), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_and_its_settings_are_found_again_by_their_rows() {
        let pages = Section::ALL.into_iter().map(SettingsPage::Section).chain([
            // An id is the user's: it may be a section's, or hold a separator.
            SettingsPage::Connection("agents".into()),
            SettingsPage::Connection("work/agent/1".into()),
            SettingsPage::Agent("connections".into()),
        ]);
        for page in pages {
            let place = |setting: Option<Setting>| Place {
                page: page.clone(),
                setting: setting.map(|setting| setting.id.into()),
            };
            assert_eq!(Place::of_row(&page.row()), Some(place(None)));
            for setting in appearance_page::SETTINGS {
                assert_eq!(Place::of_row(&setting_row(&page, setting)), Some(place(Some(setting))));
            }
        }
        assert_eq!(Place::of_row("nowhere"), None);
        assert_eq!(Place::of_row("setting/text-size/nowhere"), None);
    }
}
