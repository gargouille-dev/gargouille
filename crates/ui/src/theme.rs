//! The theme: gpui-kit's, in the colours of the Islands look, with the bundled fonts and the base
//! font size of the tokens.
//!
//! Islands: the window is a canvas, and every region (the list, an item, a dock) is an island on
//! it, rounded, without a border, a small gap apart. The colours are those of the Islands Dark and
//! Islands Light themes of [intellij-community](https://github.com/JetBrains/intellij-community)
//! (`platform/platform-resources/src/themes/islands`, Apache-2.0).

#![expect(
    clippy::disallowed_methods,
    reason = "the theme is the one place colours are written"
)]

use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxColors};
use gpui_kit::component::theme::Theme;
use gpui_kit::{
    App, Global, Hsla, Pixels, SharedString, Task, TextRun, TextSystem, WindowTextSystem, font, px, rgb, rgba,
};

use crate::tokens::{self, Radius};

/// The user's choice over the system's reduced-motion setting, which the app follows from
/// `gpui_kit::init` on (docs/design.md, Motion): [`ReduceMotionPreference::System`] follows the
/// desktop, `Reduce` and `Allow` override it. Read with `cx.reduce_motion()`.
pub use gpui_kit::base::{ReduceMotionPreference, set_reduce_motion_preference};

/// Reads the system's reduced-motion setting again, for a desktop whose changes the app isn't told
/// of live; a [`set_reduce_motion_preference`] other than `System` still wins.
pub use gpui_kit::base::apply_system_reduce_motion;

/// The light or the dark mode, as [`set_mode`] and [`ThemePreview::new`](crate::ThemePreview::new)
/// take it: gpui-kit's own, so the app names it here without reaching into gpui-kit's components.
pub use gpui_kit::component::theme::ThemeMode;

/// The family of the interface font: [Inter](https://rsms.me/inter/), under the SIL Open Font
/// License (`assets/fonts/Inter-LICENSE.txt`).
pub const FAMILY: &str = "Inter";

/// The family of the bundled monospace font, the code font until the user picks another
/// ([`set_code_font`]): [JetBrains Mono](https://www.jetbrains.com/lp/mono/), under the SIL Open
/// Font License (`assets/fonts/JetBrainsMono-LICENSE.txt`).
pub const MONO_FAMILY: &str = "JetBrains Mono";

/// The family of the emoji drawn by the interface (reactions): a subset of [Noto Color
/// Emoji](https://github.com/googlefonts/noto-emoji) 2.051 cut to the reactions the sources offer
/// and renamed, under the SIL Open Font License (`assets/fonts/NotoColorEmoji-LICENSE.txt`). Its
/// colour bitmaps draw the same everywhere, the golden images too. It maps `m` to an empty glyph:
/// gpui takes as a family only a font that has one.
#[cfg(not(target_os = "macos"))]
pub const EMOJI_FAMILY: &str = "Gargouille Emoji";

/// The family of the emoji drawn by the interface (reactions): on macOS, the interface font.
/// Core Text refuses the bundled emoji font, colour bitmaps only (`CBDT`), and draws every emoji
/// the interface font lacks in the system's Apple Color Emoji.
#[cfg(target_os = "macos")]
pub const EMOJI_FAMILY: &str = FAMILY;

/// A bundled font file: its name, for the log, and its bytes.
pub type Bundled = (&'static str, &'static [u8]);

/// Every bundled font file: the weights the type scale uses, so no system font changes how the
/// interface looks, and the emoji where the text system takes them.
pub const FONTS: &[Bundled] = &[
    ("Inter-Regular.ttf", include_bytes!("../assets/fonts/Inter-Regular.ttf")),
    ("Inter-Medium.ttf", include_bytes!("../assets/fonts/Inter-Medium.ttf")),
    (
        "Inter-SemiBold.ttf",
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    ),
    (
        "JetBrainsMono-Regular.ttf",
        include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    ),
    #[cfg(not(target_os = "macos"))]
    (
        "GargouilleEmoji.ttf",
        include_bytes!("../assets/fonts/GargouilleEmoji.ttf"),
    ),
];

/// Registers the bundled fonts. Call once, before the first window.
///
/// A font the text system rejects is skipped and logged, never the end of the app: its text
/// falls back to a system font.
///
/// # Errors
///
/// None: no font stops the app. The `Result` stays so the callers need no change.
pub fn register_fonts(cx: &mut App) -> gpui_kit::Result<()> {
    add_fonts(FONTS, |font| cx.text_system().add_fonts(vec![Cow::Borrowed(font)]));
    Ok(())
}

/// Adds each font of `fonts` on its own with `add`, so one rejected skips only itself; returns
/// how many were added.
fn add_fonts<E: std::fmt::Display>(fonts: &[Bundled], mut add: impl FnMut(&'static [u8]) -> Result<(), E>) -> usize {
    let mut added = 0;
    for &(name, bytes) in fonts {
        match add(bytes) {
            Ok(()) => added += 1,
            Err(error) => tracing::warn!("the bundled font {name} is skipped: {error}"),
        }
    }
    added
}

/// The text size the user chose, kept over theme changes: [`set_mode`] resets gpui-kit's theme.
struct TextSize(Pixels);

impl Global for TextSize {}

/// The smallest text size [`set_text_size`] takes, in pixels: the smallest the stories draw
/// (`text-size-12`), two steps under the default, as the Appearance page offers (#683).
pub const MIN_TEXT_SIZE: f32 = 12.;

/// The largest text size [`set_text_size`] takes, in pixels: the largest the stories draw
/// (`text-size-18`). The app's least window width grows with it (1090 px at 18), still within a
/// laptop's screen.
pub const MAX_TEXT_SIZE: f32 = 18.;

/// The size of body text: the rem, of which every text, space, control and radius token is a
/// multiple. [`base_font_size`](tokens::base_font_size) (14 px) until [`set_text_size`] changes it.
#[must_use]
pub fn text_size(cx: &App) -> Pixels {
    cx.try_global::<TextSize>()
        .map_or_else(tokens::base_font_size, |size| size.0)
}

/// Scales the whole interface from now on, in every window, and keeps it over theme changes: body
/// text becomes `size` and every token with it (the other text steps and the code font's size,
/// spaces, controls, rows, the kit's radii), as they are all in rems. Kept between [`MIN_TEXT_SIZE`] and
/// [`MAX_TEXT_SIZE`].
/// A size that is not a number (a hand-edited settings file) is the default.
pub fn set_text_size(size: Pixels, cx: &mut App) {
    let size = f32::from(size);
    let size = if size.is_finite() {
        px(size.clamp(MIN_TEXT_SIZE, MAX_TEXT_SIZE))
    } else {
        tokens::base_font_size()
    };
    cx.set_global(TextSize(size));
    // gpui-kit redraws every window when its theme changes; its root sets each window's rem from
    // the theme's font size.
    Theme::update(cx, |theme| scale(theme, size));
}

/// Sets the sizes of gpui-kit's theme for body text of `size`: the rem and the code font's size.
///
/// gpui-kit's radii stay at their pixels: its switch is drawn in pixels and takes its pill shape
/// only from a 4 px radius, so it would lose it below 14 px. The kit's own corners
/// ([`Radius::get`]) are in rems and scale. Until the switch is sized in rems
/// ([#711](https://github.com/gargouille-dev/gargouille/issues/711)), when these radii can scale too.
fn scale(theme: &mut Theme, size: Pixels) {
    theme.font_size = size;
    theme.mono_font_size = tokens::Typography::Mono.size().to_pixels(size);
    theme.radius = Radius::Md.pixels();
    theme.radius_lg = Radius::Lg.pixels();
}

/// The code font the user chose, kept over theme changes: [`set_mode`] resets gpui-kit's theme.
struct CodeFont(SharedString);

impl Global for CodeFont {}

/// The family code is drawn in: diffs, code blocks, terminals, inputs that show code, and every
/// identifier in the [`Mono`](tokens::Typography::Mono) step. [`MONO_FAMILY`] until
/// [`set_code_font`] picks another.
#[must_use]
pub fn code_font(cx: &App) -> SharedString {
    cx.try_global::<CodeFont>()
        .map_or_else(|| MONO_FAMILY.into(), |code| code.0.clone())
}

/// Draws code in `family` from now on, in every window, and keeps it over theme changes.
///
/// A family the machine does not have (a font uninstalled since it was chosen) is not used: code
/// stays in [`MONO_FAMILY`], and the choice is logged. [`code_font`] says which family is in use.
/// Whether it is installed is read from the installed families, once per call: about a tenth of
/// a second on macOS, so call it when the setting is read or changed, not on every frame.
pub fn set_code_font(family: impl Into<SharedString>, cx: &mut App) {
    let family = family.into();
    let installed = family.as_ref() == MONO_FAMILY
        || cx
            .text_system()
            .all_font_names()
            .iter()
            .any(|name| name.as_str() == family.as_ref());
    let family = if installed {
        family
    } else {
        tracing::warn!("the code font {family:?} is not installed: {MONO_FAMILY} stays");
        MONO_FAMILY.into()
    };
    cx.set_global(CodeFont(family.clone()));
    // gpui-kit redraws every window when its theme changes.
    Theme::update(cx, |theme| theme.mono_font_family = family);
}

/// The characters whose advances [`is_monospace`] compares: the narrowest and widest Latin
/// letters, a digit and punctuation.
const MONOSPACE_PROBE: [char; 6] = ['i', 'l', 'M', 'W', '0', '.'];

/// Whether the installed `family` is monospace: every [`MONOSPACE_PROBE`] character advances the
/// same width. gpui has no "monospace" flag on a font (its cosmic-text backend reads fontdb's
/// `monospaced` only to pick fallbacks; Core Text and DirectWrite are not asked), so the advances
/// decide, and they must be the family's own glyphs, each a different one (a family without the
/// letters draws each with one missing glyph). A family without one of them (symbols, emoji) is not a code font.
fn is_monospace(text_system: &Arc<TextSystem>, family: &str) -> bool {
    let font_id = text_system.resolve_font(&font(SharedString::from(family.to_owned())));
    let size = px(16.);
    let mut advances = MONOSPACE_PROBE.iter().map(|&character| {
        text_system
            .advance(font_id, size, character)
            .map(|advance| advance.width)
    });
    let Some(Ok(first)) = advances.next() else {
        return false;
    };
    if !advances.all(|advance| advance.is_ok_and(|width| (f32::from(width) - f32::from(first)).abs() < 0.01)) {
        return false;
    }
    // The letters are its own and drawn, not one missing glyph for each: DirectWrite gives a
    // family without them (an emoji or icon font) its missing glyph for every letter, which
    // advances alike. Shaped, the probe is the family's own glyphs, each a different one.
    let probe: String = MONOSPACE_PROBE.iter().collect();
    let run = TextRun {
        len: probe.len(),
        font: font(SharedString::from(family.to_owned())),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = WindowTextSystem::new(text_system.clone()).layout_line(probe.as_str(), size, &[run], None);
    let mut glyphs = Vec::new();
    for shaped in &line.runs {
        if shaped.font_id != font_id {
            // Drawn by a fallback: the family lacks the letter.
            return false;
        }
        glyphs.extend(shaped.glyphs.iter().map(|glyph| glyph.id));
    }
    glyphs.len() == MONOSPACE_PROBE.len() && glyphs.iter().all(|glyph| glyph.0 != 0) && {
        glyphs.sort_unstable_by_key(|glyph| glyph.0);
        glyphs.dedup();
        glyphs.len() == MONOSPACE_PROBE.len()
    }
}

/// The installed monospace families, sorted by name, the bundled [`MONO_FAMILY`] among them:
/// the choices of a code font picker.
///
/// gpui cannot tell a monospace font from a proportional one, so each family is loaded and its
/// advances of `i`, `l`, `M`, `W`, `0` and `.` compared. Loading every installed family takes a
/// while on a machine with many, and the text system is locked while each one loads (a frame
/// laid out meanwhile waits for it), and keeps them loaded: the task runs off the main thread,
/// and is meant to run once, when a picker first opens, never at startup.
pub fn monospace_families(cx: &App) -> Task<Vec<SharedString>> {
    let text_system = cx.text_system().clone();
    cx.background_executor().spawn(async move {
        text_system
            .all_font_names()
            .into_iter()
            // Hidden system families (macOS's `.SF NS`…), never offered.
            .filter(|family| !family.starts_with('.'))
            .filter(|family| is_monospace(&text_system, family))
            .map(SharedString::from)
            .collect()
    })
}

/// The surfaces of the Islands look that gpui-kit's theme has no role for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surfaces {
    /// The window behind the islands; the status bar and the window's own toolbars sit on it.
    pub canvas: Hsla,
    /// An island: the list, an item, a dock.
    pub island: Hsla,
    /// Something set into an island: a code block, a quiet field.
    pub inline: Hsla,
    /// What an agent wrote: a brief, a draft.
    pub agent: Hsla,
    /// The border of what an agent wrote.
    pub agent_border: Hsla,
    /// Behind what was just pointed at, on an island ([`Highlight`](crate::Highlight)): quieter
    /// than a selection, so what is on it reads as on the island.
    pub pointed: Hsla,
}

impl Global for Surfaces {}

/// The surfaces in use.
pub trait ActiveSurfaces {
    /// The surfaces of the current theme mode.
    fn surfaces(&self) -> Surfaces;
}

impl ActiveSurfaces for App {
    fn surfaces(&self) -> Surfaces {
        // Before `set_mode`, the surfaces of the theme's mode: like the density, never a panic.
        self.try_global::<Surfaces>()
            .copied()
            .unwrap_or_else(|| Surfaces::of(self.theme().mode.is_dark()))
    }
}

impl Surfaces {
    /// The surfaces of the dark or the light mode.
    pub(crate) fn of(dark: bool) -> Self {
        let pick = |dark_color: u32, light_color: u32| Hsla::from(rgb(if dark { dark_color } else { light_color }));
        Self {
            canvas: pick(0x26_28_2C, 0xE9_EA_EE),
            island: pick(0x19_1A_1C, 0xFF_FF_FF),
            inline: pick(0x21_23_26, 0xF7_F8_F9),
            agent: pick(0x26_1E_3C, 0xED_E8_FD),
            agent_border: pick(0x4A_38_7B, 0xA8_94_F6),
            pointed: pick(0x20_25_2F, 0xF0_F4_FD),
        }
    }
}

/// The colours of the theme by role, for what the app draws itself (a status line, a failure's
/// text): the components take theirs from the theme already.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    /// Behind everything: the window.
    pub background: Hsla,
    /// Text.
    pub foreground: Hsla,
    /// Text that says less: a count, a date, a hint.
    pub muted_foreground: Hsla,
    /// A line between parts.
    pub border: Hsla,
    /// The accent: what is chosen, what to do.
    pub primary: Hsla,
    /// Success: a check passed, something done.
    pub success: Hsla,
    /// Something to watch: a quota running low, a connection retrying.
    pub warning: Hsla,
    /// Something wrong: a failure, an error.
    pub danger: Hsla,
    /// A neutral notice.
    pub info: Hsla,
}

/// The colours in use.
pub trait ActiveColors {
    /// The colours of the current theme, by role.
    fn colors(&self) -> Colors;
}

impl ActiveColors for App {
    fn colors(&self) -> Colors {
        let theme = self.theme();
        Colors {
            background: theme.background,
            foreground: theme.foreground,
            muted_foreground: theme.muted_foreground,
            border: theme.border,
            primary: theme.primary,
            success: theme.success,
            warning: theme.warning,
            danger: theme.danger,
            info: theme.info,
        }
    }
}

/// A role of highlighted code: the highlight names drawn in it (tree-sitter's, as gpui-kit names
/// them), its colour in the dark and the light mode, and its font style.
struct SyntaxRole {
    names: &'static [&'static str],
    dark: u32,
    light: u32,
    italic: bool,
}

/// The colours of highlighted code, after the Islands themes' hues. Each one reads at 4.5:1 or
/// more on every background code is drawn on: the island, a code block, and a diff's added and
/// removed lines and the words changed in them (`tests/theme.rs`). No red and no green but the
/// strings': in a diff, those say removed and added. What no role names (variables, operators,
/// punctuation) is the text's own colour.
const SYNTAX: &[SyntaxRole] = &[
    SyntaxRole {
        names: &["comment", "comment.doc"],
        dark: 0xBF_C1_C7,
        light: 0x4F_51_57,
        italic: true,
    },
    SyntaxRole {
        names: &["keyword", "tag", "title"],
        dark: 0xEB_B6_94,
        light: 0x00_33_B3,
        italic: false,
    },
    SyntaxRole {
        names: &[
            "string",
            "string.escape",
            "string.regex",
            "string.special",
            "string.special.symbol",
            "text.literal",
            "text.code.span",
        ],
        dark: 0x9E_D4_A4,
        light: 0x0A_5E_1E,
        italic: false,
    },
    SyntaxRole {
        names: &["number"],
        dark: 0x7F_D3_DE,
        light: 0x12_40_B8,
        italic: false,
    },
    SyntaxRole {
        names: &["boolean", "constant", "enum", "variant", "variable.special"],
        dark: 0xE8_C4_7A,
        light: 0x75_47_00,
        italic: false,
    },
    SyntaxRole {
        names: &["function", "constructor"],
        dark: 0x91_C5_FA,
        light: 0x00_56_6B,
        italic: false,
    },
    SyntaxRole {
        names: &["type"],
        dark: 0xD6_BC_F8,
        light: 0x5A_2D_A8,
        italic: false,
    },
    SyntaxRole {
        names: &["property", "label"],
        dark: 0xD9_B5_E7,
        light: 0x6A_2A_8C,
        italic: false,
    },
    SyntaxRole {
        names: &["attribute", "preproc"],
        dark: 0xE3_D0_8A,
        light: 0x66_4E_00,
        italic: false,
    },
    SyntaxRole {
        names: &["link_text", "link_uri"],
        dark: 0xA2_C1_FF,
        light: 0x1E_4D_A4,
        italic: false,
    },
];

/// The highlight theme of the dark or the light mode: gpui-kit's, with the syntax colours of
/// [`SYNTAX`].
fn highlight_theme(dark: bool) -> Arc<HighlightTheme> {
    let mut names = serde_json::Map::new();
    for role in SYNTAX {
        let color = format!("#{:06X}", if dark { role.dark } else { role.light });
        let style = if role.italic { "italic" } else { "normal" };
        for name in role.names {
            names.insert(
                (*name).to_owned(),
                serde_json::json!({ "color": color, "font_style": style }),
            );
        }
    }
    names.insert("emphasis".to_owned(), serde_json::json!({ "font_style": "italic" }));
    names.insert("emphasis.strong".to_owned(), serde_json::json!({ "font_weight": 700 }));
    let mut theme = if dark {
        HighlightTheme::default_dark()
    } else {
        HighlightTheme::default_light()
    };
    match serde_json::from_value::<SyntaxColors>(serde_json::Value::Object(names)) {
        Ok(syntax) => Arc::make_mut(&mut theme).style.syntax = syntax,
        // `SYNTAX` is fixed: a name gpui-kit refuses is a mistake the tests catch.
        Err(error) => tracing::error!("the syntax colours are refused, gpui-kit's stay: {error}"),
    }
    theme
}

/// The colour of a field's border, dark then light: also the ink of a [`ThemePreview`](crate::ThemePreview).
const INPUT: (u32, u32) = (0x40_43_4A, 0xD1_D3_D9);

/// The page and the ink of a picture of the dark or the light mode, whatever the mode in use:
/// the island, and lines in the colour of a field's border, as quiet as text seen from afar.
pub(crate) fn preview_colors(dark: bool) -> (Hsla, Hsla) {
    let ink = Hsla::from(rgb(if dark { INPUT.0 } else { INPUT.1 }));
    (Surfaces::of(dark).island, ink)
}

/// Switches the theme to `mode`, in the Islands colours, then sets what a theme change resets: the
/// bundled interface font, the code font ([`code_font`]) and the text size ([`text_size`]).
pub fn set_mode(mode: ThemeMode, cx: &mut App) {
    Theme::change(mode, None, cx);
    let dark = mode.is_dark();
    let pick = |dark_color: u32, light_color: u32| Hsla::from(rgb(if dark { dark_color } else { light_color }));
    let pick_alpha = |dark_color: u32, light_color: u32| Hsla::from(rgba(if dark { dark_color } else { light_color }));
    let surfaces = Surfaces::of(dark);
    cx.set_global(surfaces);
    let size = text_size(cx);
    let code = code_font(cx);
    Theme::update(cx, |theme| {
        theme.font_family = FAMILY.into();
        theme.mono_font_family = code;
        scale(theme, size);
        theme.shadow = true;
        theme.highlight_theme = highlight_theme(dark);

        let accent = Hsla::from(rgb(0x38_71_E1));
        let c = &mut theme.colors;
        c.background = surfaces.island;
        c.foreground = pick(0xD1_D3_D9, 0x00_00_00);
        c.muted = surfaces.inline;
        c.muted_foreground = pick(0x9F_A2_A8, 0x5F_62_69);
        c.border = pick(0x2F_31_35, 0xE4_E5_E9);
        c.input = pick(INPUT.0, INPUT.1);
        // The focus: a soft accent, as shadcn's ring is a soft neutral. gpui-kit draws it as the
        // focused control's border and, at half strength, a band outside it: in the full accent
        // that read as a thick double border (#500); softer, the edge reads as one line.
        c.ring = pick(0x3D_5E_9E, 0x8F_AE_EE);
        c.primary = accent;
        c.primary_hover = pick(0x4A_80_EB, 0x4A_80_EB);
        c.primary_active = pick(0x2E_63_CC, 0x2E_63_CC);
        c.primary_foreground = pick(0xFF_FF_FF, 0xFF_FF_FF);
        c.button_primary = accent;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_primary_foreground = c.primary_foreground;
        c.link = pick(0x71_A1_FE, 0x2F_5E_B9);
        c.link_hover = c.link;
        c.selection = pick(0x2A_43_71, 0xD0_DF_FE);
        c.accent = pick_alpha(0xFF_FF_FF_17, 0x00_00_00_12);
        c.list = surfaces.island;
        c.list_hover = pick_alpha(0xFF_FF_FF_10, 0x00_00_00_08);
        c.list_active = pick(0x2A_43_71, 0xD0_DF_FE);
        c.list_active_border = c.list_active;
        c.secondary = surfaces.inline;
        c.secondary_hover = pick_alpha(0xFF_FF_FF_17, 0x00_00_00_12);
        c.secondary_active = pick_alpha(0xFF_FF_FF_29, 0x00_00_00_20);
        c.popover = pick(0x26_28_2C, 0xFF_FF_FF);
        c.title_bar = surfaces.canvas;
        c.title_bar_border = surfaces.canvas;
        c.tab_bar = surfaces.island;
        c.tab = surfaces.island;
        // Neutral: a tinted tab read as a second selection, competing with the list's.
        c.tab_active = surfaces.inline;
        c.tab_foreground = c.muted_foreground;
        c.tab_active_foreground = c.foreground;
        c.sidebar = surfaces.island;
        c.sidebar_border = surfaces.island;
        c.sidebar_foreground = c.foreground;
        c.sidebar_accent = c.list_active;
        c.sidebar_accent_foreground = c.foreground;
        c.success = pick(0x6D_B0_83, 0x33_85_55);
        c.warning = pick(0xD5_96_37, 0xA5_69_06);
        c.danger = pick(0xF5_7E_84, 0xC5_4E_58);
        c.info = c.link;
        // Text on a status colour: the dark mode's are light, white or the colour itself does not read.
        let on_status = pick(0x19_1A_1C, 0xFF_FF_FF);
        c.danger_foreground = on_status;
        c.success_foreground = on_status;
        c.warning_foreground = on_status;
        c.info_foreground = on_status;
        c.blue = accent;
        c.scrollbar_thumb = pick_alpha(0xFF_FF_FF_29, 0x00_00_00_29);
        c.scrollbar_thumb_hover = pick_alpha(0xFF_FF_FF_47, 0x00_00_00_47);
        c.skeleton = surfaces.inline;
        // A Markdown table's head: the inline surface, as a code block, its words muted.
        c.table_head = surfaces.inline;
        c.table_head_foreground = c.muted_foreground;
        // A description list's names, muted beside their values; on a bordered one, their cells
        // as a table's head.
        c.description_list_label = surfaces.inline;
        c.description_list_label_foreground = c.muted_foreground;
    });
}

/// The colour of `source`'s mark in the current theme mode.
#[must_use]
pub fn source_color(source: &gargouille_model::SourceIdentity, cx: &App) -> Hsla {
    use gpui_kit::component::ActiveTheme as _;
    let value = if cx.theme().mode.is_dark() {
        source.color_dark
    } else {
        source.color_light
    };
    Hsla::from(rgb(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    // That each font loads on the platform's own text system is `tests/fonts.rs`: macOS builds
    // its platform only on the main thread, where no `#[test]` runs.

    #[test]
    fn a_family_without_the_letters_is_no_code_font() {
        // As DirectWrite answers for a family without Latin letters (an emoji or icon font):
        // every letter is the same missing glyph, so they all advance alike.
        let text_system = Arc::new(TextSystem::new(Arc::new(gpui_kit::NoopTextSystem::new())));
        assert!(
            !is_monospace(&text_system, "Segoe MDL2 Assets"),
            "letters drawn by one glyph are not monospace letters"
        );
    }

    #[test]
    fn a_rejected_font_is_skipped_and_the_others_still_added() {
        let fonts: &[Bundled] = &[FONTS[0], ("broken.ttf", b"not a font"), FONTS[1]];
        let mut given = Vec::new();
        let added = add_fonts(fonts, |bytes| {
            given.push(bytes);
            if bytes == b"not a font" {
                Err("Could not load an embedded font.")
            } else {
                Ok(())
            }
        });
        assert_eq!(added, 2);
        assert_eq!(
            given,
            [FONTS[0].1, b"not a font".as_slice(), FONTS[1].1],
            "each font on its own, in order"
        );
    }
}
