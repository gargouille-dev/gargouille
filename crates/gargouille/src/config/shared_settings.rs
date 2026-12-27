//! `settings.toml` as every window shares it: one file, one writer ([`SharedSettings`]). Its
//! `[appearance]` holds for every window at once, those open and those opened later: the theme
//! (System follows the desktop while Gargouille runs; Light or Dark is forced on the native
//! windows too), the density, the text size, the code font, and whether motion is reduced (as the
//! system says until chosen: followed as it changes on Linux, read again as a window comes forward
//! on macOS and Windows).

use std::path::PathBuf;

use gargouille_ui::theme::{self, ReduceMotionPreference};
use gargouille_ui::tokens::{self, ActiveDensity as _};
use gpui_kit::{App, AppContext as _, Context, Entity, Global, Pixels, SharedString, Task, WindowAppearance};

use crate::config::app_settings::{
    AppSettings, AppSettingsFile, Appearance, AutomaticUpdates, Density, DiscussionOrder, Theme,
};

/// `settings.toml`, read once and shared: Settings shows and changes it, the windows look as its
/// `[appearance]` says.
#[derive(Debug)]
pub struct SharedSettings {
    file: AppSettingsFile,
    /// The installed monospace families, the code font's choices: looked for once, when first
    /// asked ([`SharedSettings::monospace_families`]).
    monospace: Monospace,
}

/// Where the looking for the installed monospace families is.
#[derive(Debug, Default)]
enum Monospace {
    /// Not asked yet.
    #[default]
    NotLooked,
    /// Looking, off the main thread.
    Looking(#[expect(dead_code, reason = "held for the looking to go on")] Task<()>),
    /// Found, sorted by name.
    Found(Vec<SharedString>),
}

/// The app's [`SharedSettings`].
struct Installed(Entity<SharedSettings>);

impl Global for Installed {}

impl SharedSettings {
    /// Reads `settings.toml` at `path` and applies its appearance to every window; the one
    /// already installed when it reads the same file.
    pub fn install(path: PathBuf, cx: &mut App) -> Entity<Self> {
        if let Some(installed) = Self::global(cx)
            && installed.read(cx).file.path() == path
        {
            return installed;
        }
        let shared = cx.new(|_| Self {
            file: AppSettingsFile::load(path),
            monospace: Monospace::default(),
        });
        cx.set_global(Installed(shared.clone()));
        let appearance = shared.read(cx).file.settings().appearance.clone();
        apply(None, &appearance, cx);
        shared
    }

    /// The installed one, once a window opened.
    #[must_use]
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<Installed>().map(|installed| installed.0.clone())
    }

    /// `settings.toml` as read and changed.
    #[must_use]
    pub fn file(&self) -> &AppSettingsFile {
        &self.file
    }

    /// What holds for this run.
    #[must_use]
    pub fn settings(&self) -> &AppSettings {
        self.file.settings()
    }

    /// The appearance forced on the native windows (their title bar, on macOS): the theme chosen,
    /// or `None` with System, the desktop's.
    #[must_use]
    pub fn forced_appearance(&self) -> Option<WindowAppearance> {
        forced(self.file.settings().appearance.theme)
    }

    /// Holds `settings` for this run, every window taking their appearance at once, and writes
    /// them ([`AppSettingsFile::save`]).
    ///
    /// # Errors
    ///
    /// When the file cannot be written, or may not be: the settings hold until Gargouille quits.
    pub fn save(&mut self, settings: AppSettings, cx: &mut Context<Self>) -> std::io::Result<()> {
        let before = self.file.settings().appearance.clone();
        let written = self.file.save(settings);
        let appearance = self.file.settings().appearance.clone();
        if appearance != before {
            apply(Some(&before), &appearance, cx);
        }
        cx.notify();
        written
    }

    /// Makes `theme` the theme, the rest as it is now, and writes it.
    ///
    /// # Errors
    ///
    /// As [`SharedSettings::save`].
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) -> std::io::Result<()> {
        let mut settings = self.file.settings().clone();
        settings.appearance.theme = theme;
        self.save(settings, cx)
    }

    /// Makes `density` the density, the rest as it is now, and writes it.
    ///
    /// # Errors
    ///
    /// As [`SharedSettings::save`].
    pub fn set_density(&mut self, density: Density, cx: &mut Context<Self>) -> std::io::Result<()> {
        let mut settings = self.file.settings().clone();
        settings.appearance.density = density;
        self.save(settings, cx)
    }

    /// Makes `size` (one of [`TEXT_SIZES`](crate::config::app_settings::TEXT_SIZES)) the text size, the
    /// rest as it is now, and writes it.
    ///
    /// # Errors
    ///
    /// As [`SharedSettings::save`].
    pub fn set_text_size(&mut self, size: u8, cx: &mut Context<Self>) -> std::io::Result<()> {
        let mut settings = self.file.settings().clone();
        settings.appearance.text_size = size;
        self.save(settings, cx)
    }

    /// Makes `family` the code font (`None`: the bundled one), the rest as it is now, and writes
    /// it.
    ///
    /// # Errors
    ///
    /// As [`SharedSettings::save`].
    pub fn set_code_font(&mut self, family: Option<String>, cx: &mut Context<Self>) -> std::io::Result<()> {
        let mut settings = self.file.settings().clone();
        settings.appearance.code_font = family;
        self.save(settings, cx)
    }

    /// Makes `order` the order every item's discussion reads in, the rest as it is now, and writes
    /// it.
    ///
    /// # Errors
    ///
    /// As [`SharedSettings::save`].
    pub fn set_discussion_order(&mut self, order: DiscussionOrder, cx: &mut Context<Self>) -> std::io::Result<()> {
        let mut settings = self.file.settings().clone();
        settings.discussion_order = order;
        self.save(settings, cx)
    }

    /// Has the app look for newer versions by itself, or not, the rest as it is now, and writes it.
    ///
    /// # Errors
    ///
    /// As [`SharedSettings::save`].
    pub fn set_automatic_updates(&mut self, automatic: bool, cx: &mut Context<Self>) -> std::io::Result<()> {
        let mut settings = self.file.settings().clone();
        settings.automatic_updates = AutomaticUpdates(automatic);
        self.save(settings, cx)
    }

    /// Makes `root` where new sessions' folders are made (`None`: the data directory's), the rest
    /// as it is now, and writes it.
    ///
    /// # Errors
    ///
    /// As [`SharedSettings::save`].
    pub fn set_sessions_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) -> std::io::Result<()> {
        let mut settings = self.file.settings().clone();
        settings.sessions_root = root;
        self.save(settings, cx)
    }

    /// Reduces motion or allows it, whatever the system says from now on, and writes it.
    ///
    /// # Errors
    ///
    /// As [`SharedSettings::save`].
    pub fn set_reduce_motion(&mut self, reduce: bool, cx: &mut Context<Self>) -> std::io::Result<()> {
        let mut settings = self.file.settings().clone();
        settings.appearance.reduce_motion = Some(reduce);
        self.save(settings, cx)
    }

    /// The installed monospace families, sorted, the bundled one among them; `None` while they
    /// are looked for. The Appearance page asks as its code font's picker first opens. The first
    /// call starts looking ([`theme::monospace_families`]: every installed family is loaded, off
    /// the main thread), once for the app; it notifies when they are found.
    pub fn monospace_families(&mut self, cx: &mut Context<Self>) -> Option<&[SharedString]> {
        if matches!(self.monospace, Monospace::NotLooked) {
            let looking = theme::monospace_families(cx);
            self.monospace = Monospace::Looking(cx.spawn(async move |this, cx| {
                let found = looking.await;
                this.update(cx, |this, cx| {
                    this.monospace = Monospace::Found(found);
                    cx.notify();
                })
                .ok();
            }));
        }
        self.found_monospace_families()
    }

    /// The installed monospace families once found ([`SharedSettings::monospace_families`]),
    /// without looking for them.
    #[must_use]
    pub fn found_monospace_families(&self) -> Option<&[SharedString]> {
        match &self.monospace {
            Monospace::Found(families) => Some(families),
            Monospace::NotLooked | Monospace::Looking(_) => None,
        }
    }

    /// A window came forward: the system's reduced motion is read again, for the platforms that
    /// do not say when it changes (macOS and Windows: gpui-base follows it live on Linux only). A
    /// choice of the user's (`reduce_motion` set) stays.
    pub fn window_came_forward(cx: &mut App) {
        theme::apply_system_reduce_motion(cx);
    }

    /// A window says it is light or dark: it opened, or the desktop turned. System follows it;
    /// with Light or Dark forced, a window says the forced one (macOS), which is not the desktop's.
    pub fn desktop_changed(&mut self, appearance: WindowAppearance, cx: &mut Context<Self>) {
        if self.forced_appearance().is_none() {
            theme::set_mode(appearance.into(), cx);
        }
    }
}

/// The appearance `theme` forces on the native windows; none for System.
fn forced(theme: Theme) -> Option<WindowAppearance> {
    match theme {
        Theme::System => None,
        Theme::Light => Some(WindowAppearance::Light),
        Theme::Dark => Some(WindowAppearance::Dark),
    }
}

/// Every window takes `appearance`, redrawn, the native ones too (and those opened later: the
/// platform's appearance is the app's). System is the desktop's, read once nothing is forced.
/// What is as `before` was (`None`: nothing applied yet) is left as it is: the code font is
/// checked against the installed families, and motion's owner is the system until chosen.
fn apply(before: Option<&Appearance>, appearance: &Appearance, cx: &mut App) {
    if before.is_none_or(|before| before.theme != appearance.theme) {
        let forced = forced(appearance.theme);
        cx.set_window_appearance(forced);
        let mode = forced.unwrap_or_else(|| cx.window_appearance());
        theme::set_mode(mode.into(), cx);
    }
    let density = match appearance.density {
        Density::Compact => tokens::Density::Compact,
        Density::Comfortable => tokens::Density::Comfortable,
    };
    if cx.density() != density {
        tokens::set_density(density, cx);
    }
    if before.is_none_or(|before| before.text_size != appearance.text_size) {
        // The user's size, in pixels, not a token: the tokens scale from it.
        theme::set_text_size(Pixels::from(f32::from(appearance.text_size)), cx);
    }
    if before.is_none_or(|before| before.code_font != appearance.code_font) {
        let family = appearance.code_font.as_deref().unwrap_or(theme::MONO_FAMILY);
        theme::set_code_font(family.to_owned(), cx);
    }
    // At start, the system already owns it unless the file chose.
    let motion_changed = match before {
        None => appearance.reduce_motion.is_some(),
        Some(before) => before.reduce_motion != appearance.reduce_motion,
    };
    if motion_changed {
        let preference = match appearance.reduce_motion {
            None => ReduceMotionPreference::System,
            Some(true) => ReduceMotionPreference::Reduce,
            Some(false) => ReduceMotionPreference::Allow,
        };
        theme::set_reduce_motion_preference(preference, cx);
    }
}
