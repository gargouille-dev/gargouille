//! `ui.toml`, in the state directory: how the user left the window (the side panels' width, the
//! side panel collapsed, the notice that briefs are off dismissed, the tabs open), read at start and
//! written when it changes. It is the app's, not the user's to edit; like every file of Gargouille's, it
//! has a required `version` (docs/configuration.md).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::open_tabs::{self, OpenTabs};

/// The version of `ui.toml` this build reads and writes. Additive changes keep it; a breaking
/// change bumps it.
pub const UI_STATE_VERSION: u32 = 1;

/// How the user left the window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiState {
    /// The width of the side panels, in rems (the base font size's): `None` until resized.
    pub side_panel_width: Option<f32>,
    /// The side panel collapsed: the rail and the centre only.
    pub side_panel_collapsed: bool,
    /// The notice that briefs are off (no model chosen) was dismissed: neither the inbox's hint
    /// nor the card in an item's page shows it again.
    pub briefs_off_dismissed: bool,
    /// The tabs open.
    pub open: OpenTabs,
}

/// Whether the notice that briefs are off was dismissed ([`UiState::briefs_off_dismissed`]): the
/// windows', read by the inbox's hint and an item's page; the workspace stores it in `ui.toml`.
#[derive(Debug, Clone, Copy, Default)]
pub struct BriefsOffDismissed(bool);

impl gpui_kit::Global for BriefsOffDismissed {}

impl BriefsOffDismissed {
    /// Whether it was dismissed.
    #[must_use]
    pub fn get(cx: &gpui_kit::App) -> bool {
        cx.try_global::<Self>().is_some_and(|dismissed| dismissed.0)
    }

    /// Says whether it was dismissed; the windows are drawn again when it changes.
    pub fn set(dismissed: bool, cx: &mut gpui_kit::App) {
        if cx.has_global::<Self>() && Self::get(cx) == dismissed {
            return;
        }
        cx.set_global(Self(dismissed));
        cx.refresh_windows();
    }
}

/// The file as written.
#[derive(Deserialize)]
struct File {
    version: Option<u32>,
    side_panel_width: Option<f32>,
    #[serde(default)]
    side_panel_collapsed: bool,
    #[serde(default)]
    briefs_off_dismissed: bool,
    /// Each read on its own: one a newer version added leaves the others.
    #[serde(default)]
    tabs: Vec<toml::Value>,
    /// Anything else: a newer version's additions, or a typo.
    #[serde(flatten)]
    other: toml::Table,
}

/// The file as this build writes it.
#[derive(Serialize)]
struct Written {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    side_panel_width: Option<f32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    side_panel_collapsed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    briefs_off_dismissed: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tabs: Vec<open_tabs::Written>,
}

/// Why `ui.toml` was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Not TOML of this shape, without a `version`, or a version there is none of: written anew.
    Invalid(String),
    /// Written by a newer Gargouille: left as it is.
    Newer(String),
}

impl UiState {
    /// Parses `ui.toml` text; the warnings are keys this build does not know.
    ///
    /// # Errors
    ///
    /// When the text is not TOML of this shape, has no `version`, `version = 0`, or a newer one
    /// than this build reads.
    pub fn parse(text: &str) -> Result<(Self, Vec<String>), Refused> {
        let file: File = toml::from_str(text).map_err(|error| Refused::Invalid(format!("ui.toml: {error}")))?;
        match file.version {
            None => {
                return Err(Refused::Invalid(format!(
                    "ui.toml has no `version`: this build writes `version = {UI_STATE_VERSION}`"
                )));
            }
            Some(0) => return Err(Refused::Invalid("ui.toml has `version = 0`: there is none".to_owned())),
            Some(version) if version > UI_STATE_VERSION => {
                return Err(Refused::Newer(format!(
                    "ui.toml is version {version}, written by a newer Gargouille; this one reads version \
                     {UI_STATE_VERSION}"
                )));
            }
            Some(_) => {}
        }
        let mut warnings: Vec<String> = file
            .other
            .keys()
            .map(|key| format!("ui.toml: `{key}` is unknown to this version, left out"))
            .collect();
        let (open, left_out) = OpenTabs::read(file.tabs);
        warnings.extend(left_out);
        let side_panel_width = file.side_panel_width.filter(|width| width.is_finite() && *width > 0.0);
        Ok((
            Self {
                side_panel_width,
                side_panel_collapsed: file.side_panel_collapsed,
                briefs_off_dismissed: file.briefs_off_dismissed,
                open,
            },
            warnings,
        ))
    }

    /// The text of `ui.toml` for this state.
    #[must_use]
    pub fn to_toml(&self) -> String {
        let written = Written {
            version: UI_STATE_VERSION,
            side_panel_width: self.side_panel_width,
            side_panel_collapsed: self.side_panel_collapsed,
            briefs_off_dismissed: self.briefs_off_dismissed,
            tabs: self.open.written(),
        };
        toml::to_string(&written).unwrap_or_else(|error| unreachable!("a plain table serializes: {error}"))
    }
}

/// `ui.toml` at its path: what it said at start, and whether this build may write it.
#[derive(Debug, Clone)]
pub struct UiStateFile {
    path: PathBuf,
    /// What is on disk, as this build understands it.
    saved: UiState,
    /// False when a newer Gargouille wrote it, or it could not be read: this one leaves it as it is.
    writable: bool,
}

impl UiStateFile {
    /// Reads `path`. A missing file is the defaults; a file this build refuses is the defaults too,
    /// logged, and written anew unless a newer Gargouille wrote it; a file that cannot be read is
    /// the defaults, and left as it is.
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        let (saved, writable) = match std::fs::read_to_string(&path) {
            Ok(text) => match UiState::parse(&text) {
                Ok((state, warnings)) => {
                    for warning in warnings {
                        tracing::warn!("{warning}");
                    }
                    (state, true)
                }
                Err(Refused::Invalid(why)) => {
                    tracing::warn!("{why}; the window starts as it comes, and the file is written anew");
                    (UiState::default(), true)
                }
                Err(Refused::Newer(why)) => {
                    tracing::warn!("{why}; the window starts as it comes, and the file is left as it is");
                    (UiState::default(), false)
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (UiState::default(), true),
            Err(error) => {
                // It may be a newer Gargouille's, or fine again later: never written over.
                tracing::warn!(
                    "cannot read {}: {error}; the window starts as it comes, and the file is left as it is",
                    path.display()
                );
                (UiState::default(), false)
            }
        };
        Self { path, saved, writable }
    }

    /// What the file says.
    #[must_use]
    pub fn state(&self) -> &UiState {
        &self.saved
    }

    /// Writes `state` when it differs from what is on disk and this build may write the file; it
    /// is taken as saved only once written, so a failed write is tried again on the next change.
    ///
    /// # Errors
    ///
    /// When the file cannot be written; what is on disk is unchanged.
    pub fn save(&mut self, state: &UiState) -> std::io::Result<()> {
        if !self.writable || *state == self.saved {
            return Ok(());
        }
        crate::common::files::write(&self.path, &state.to_toml())?;
        self.saved.clone_from(state);
        Ok(())
    }

    /// Where the file is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_required_and_a_newer_one_refused() {
        assert!(matches!(
            UiState::parse("side_panel_width = 30.0\n"),
            Err(Refused::Invalid(_))
        ));
        assert!(matches!(UiState::parse("version = 0\n"), Err(Refused::Invalid(_))));
        let Err(Refused::Newer(newer)) = UiState::parse("version = 2\n") else {
            panic!("a newer version is refused as newer")
        };
        assert!(newer.contains("written by a newer Gargouille"), "{newer}");
        assert!(matches!(UiState::parse("version = "), Err(Refused::Invalid(_))));
        assert_eq!(
            UiState::parse("version = 1\n").unwrap(),
            (UiState::default(), Vec::new())
        );
    }

    #[test]
    fn unknown_keys_are_warnings_and_what_it_writes_it_reads() {
        let (state, warnings) = UiState::parse("version = 1\nside_panel_width = 25.5\ntheme = \"dark\"\n").unwrap();
        assert_eq!(state.side_panel_width, Some(25.5));
        assert_eq!(warnings, ["ui.toml: `theme` is unknown to this version, left out"]);
        let written = state.to_toml();
        assert!(written.starts_with("version = 1\n"), "{written}");
        assert_eq!(UiState::parse(&written).unwrap().0, state);
        let none = UiState::parse("version = 1\nside_panel_width = -3.0\n").unwrap().0;
        assert_eq!(none.side_panel_width, None, "a width that cannot be is left out");
    }

    #[test]
    fn the_side_panel_collapsed_is_written_only_when_it_is() {
        let (state, warnings) = UiState::parse("version = 1\nside_panel_collapsed = true\n").unwrap();
        assert!(state.side_panel_collapsed);
        assert!(warnings.is_empty(), "{warnings:?}");
        let written = state.to_toml();
        assert_eq!(written, "version = 1\nside_panel_collapsed = true\n");
        assert_eq!(UiState::parse(&written).unwrap().0, state);
        assert_eq!(UiState::default().to_toml(), "version = 1\n", "shown is the default");
    }

    #[test]
    fn the_briefs_off_notice_dismissed_is_written_only_when_it_is() {
        let (state, warnings) = UiState::parse("version = 1\nbriefs_off_dismissed = true\n").unwrap();
        assert!(state.briefs_off_dismissed);
        assert!(warnings.is_empty(), "{warnings:?}");
        let written = state.to_toml();
        assert_eq!(written, "version = 1\nbriefs_off_dismissed = true\n");
        assert_eq!(UiState::parse(&written).unwrap().0, state);
        assert!(!UiState::default().briefs_off_dismissed, "shown is the default");
    }

    #[test]
    fn the_open_tabs_are_written_in_order_with_the_one_in_front() {
        use gargouille_engine::ViewId;
        use gargouille_model::agent::SessionKey;

        use crate::config::open_tabs::Opened;

        let item: gargouille_model::ItemKey = "github:github.com/acme/widget!12".parse().unwrap();
        let state = UiState {
            side_panel_width: Some(25.0),
            open: OpenTabs {
                tabs: vec![
                    Opened::Item(item.clone()),
                    Opened::Session(SessionKey(7)),
                    Opened::Review(item),
                    Opened::View(ViewId::ReviewRequests),
                    Opened::View(ViewId::Authored),
                    Opened::View(ViewId::Assigned),
                    Opened::View(ViewId::List("mine".into())),
                    Opened::View(ViewId::Board("roadmap".into())),
                    Opened::View(ViewId::Saved(3)),
                ],
                active: Some(1),
            },
            ..UiState::default()
        };
        let written = state.to_toml();
        assert!(
            written.contains("[[tabs]]\nkind = \"session\"\nsession = 7\nactive = true\n"),
            "{written}"
        );
        assert_eq!(UiState::parse(&written).unwrap(), (state, Vec::new()), "{written}");
    }

    #[test]
    fn a_tab_not_understood_is_left_out_and_the_others_stay() {
        use gargouille_model::agent::SessionKey;

        use crate::config::open_tabs::Opened;

        let (state, warnings) = UiState::parse(
            "version = 1\n\
             [[tabs]]\nkind = \"terminal\"\nterminal = 1\n\
             [[tabs]]\nkind = \"session\"\nsession = \"one\"\n\
             [[tabs]]\nkind = \"session\"\nsession = 1\n\
             [[tabs]]\nkind = \"session\"\nsession = 1\n\
             [[tabs]]\nkind = \"session\"\nsession = 2\nactive = true\n",
        )
        .unwrap();
        assert_eq!(
            state.open,
            OpenTabs {
                tabs: vec![Opened::Session(SessionKey(1)), Opened::Session(SessionKey(2))],
                active: Some(1),
            }
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
    }

    #[test]
    fn the_settings_tabs_of_before_are_left_out_without_a_word() {
        use gargouille_model::agent::SessionKey;

        use crate::config::open_tabs::Opened;

        const SETTINGS: &str = "[[tabs]]\nkind = \"settings\"\nsection = \"agents\"\n\
                                [[tabs]]\nkind = \"connection\"\nconnection = \"work\"\n\
                                [[tabs]]\nkind = \"agent\"\nagent = \"fake\"\n";
        let session = |key: i64| format!("[[tabs]]\nkind = \"session\"\nsession = {key}\n");
        let read = |tabs: &str| {
            let (state, warnings) = UiState::parse(&format!("version = 1\n{tabs}")).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            state.open
        };
        let kept = |active| OpenTabs {
            tabs: vec![Opened::Session(SessionKey(1)), Opened::Session(SessionKey(2))],
            active,
        };
        let (one, two) = (session(1), session(2));
        assert_eq!(read(&format!("{one}active = true\n{SETTINGS}{two}")), kept(Some(0)));
        assert_eq!(
            read(&format!("{one}{SETTINGS}active = true\n{two}")),
            kept(Some(1)),
            "in front, its neighbour after it takes its place"
        );
        assert_eq!(
            read(&format!("{one}{two}{SETTINGS}active = true\n")),
            kept(Some(1)),
            "the last one, with none after it"
        );
        assert_eq!(read(&format!("{SETTINGS}active = true\n")), OpenTabs::default());
    }
}
