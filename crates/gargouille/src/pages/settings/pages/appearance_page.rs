//! The Appearance page, as round 9 chose it (`settings-appearance`): the theme's cards, then the
//! text and layout (text size, density, code font, the discussions' order), then the language and
//! motion. Each change holds at once in every window and is written to `settings.toml`
//! ([`SharedSettings`]).

use gargouille_ui::theme::{self, ThemeMode};
use gargouille_ui::tokens::{ControlSize, Width};
use gargouille_ui::{
    AlertVariant, FoundState, IndexPath, ItemGroup, LazyOptions, LazySelectEvent, LazySelectState, Notification,
    RadioCard, RadioCards, SearchableListItem, SearchableVec, Select, SelectEvent, SelectState, Switch, ThemePreview,
    Toggle, ToggleGroup, push_notification,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window};

use crate::config::app_settings::{Appearance, DEFAULT_TEXT_SIZE, Density, DiscussionOrder, TEXT_SIZES, Theme};
use crate::config::shared_settings::SharedSettings;
use crate::pages::settings::components::{file_refused, form_section, frame, page, surface};
use crate::pages::settings::setting::Setting;
use crate::text;

/// The themes, as the cards show them, with the mode each card's picture is drawn in (`None`:
/// the system's, half and half).
const THEMES: [(Theme, &str, Option<ThemeMode>); 3] = [
    (Theme::System, "system", None),
    (Theme::Light, "light", Some(ThemeMode::Light)),
    (Theme::Dark, "dark", Some(ThemeMode::Dark)),
];

/// The densities, as the toggles show them.
const DENSITIES: [(Density, &str); 2] = [(Density::Comfortable, "comfortable"), (Density::Compact, "compact")];

/// The orders a discussion reads in, as the toggles show them.
const ORDERS: [(DiscussionOrder, &str); 2] = [
    (DiscussionOrder::NewestFirst, "newest_first"),
    (DiscussionOrder::OldestFirst, "oldest_first"),
];

/// One choice of a select: what it shows, and what choosing it sets.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Pick<V> {
    title: SharedString,
    value: V,
}

impl<V: Clone + PartialEq> SearchableListItem for Pick<V> {
    type Value = V;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &V {
        &self.value
    }
}

/// A select of `V`s.
type PickState<V> = Entity<SelectState<SearchableVec<Pick<V>>>>;

/// The code font's select: its choices come once it opens, the installed families looked for.
type FontState = Entity<LazySelectState<SearchableVec<Pick<Option<String>>>>>;

/// The text sizes, smallest first: the default says so.
fn text_sizes() -> Vec<Pick<u8>> {
    TEXT_SIZES
        .map(|size| Pick {
            title: if size == DEFAULT_TEXT_SIZE {
                rust_i18n::t!("settings.appearance.text_size.default", size = size)
                    .into_owned()
                    .into()
            } else {
                size.to_string().into()
            },
            value: size,
        })
        .collect()
}

/// The code fonts: the bundled one, the `installed` monospace families (`None` while they are
/// looked for), and the one `chosen` when it is none of them, said not installed unless it is
/// the family `in_use`.
fn code_fonts(chosen: Option<&str>, installed: Option<&[SharedString]>, in_use: &str) -> Vec<Pick<Option<String>>> {
    let bundled = Pick {
        title: rust_i18n::t!("settings.appearance.code_font.bundled", family = theme::MONO_FAMILY)
            .into_owned()
            .into(),
        value: None,
    };
    let mut fonts: Vec<_> = std::iter::once(bundled)
        .chain(
            installed
                .unwrap_or_default()
                .iter()
                .filter(|family| family.as_ref() != theme::MONO_FAMILY)
                .map(|family| Pick {
                    title: family.clone(),
                    value: Some(family.to_string()),
                }),
        )
        .collect();
    if let Some(chosen) = chosen
        && !fonts.iter().any(|font| font.value.as_deref() == Some(chosen))
    {
        let title = if chosen == in_use {
            chosen.to_owned()
        } else {
            rust_i18n::t!("settings.appearance.code_font.missing", family = chosen).into_owned()
        };
        fonts.push(Pick {
            title: title.into(),
            value: Some(chosen.to_owned()),
        });
    }
    fonts
}

/// The row of `value` among `picks`.
fn row_of<V: PartialEq>(picks: &[Pick<V>], value: &V) -> Option<IndexPath> {
    picks
        .iter()
        .position(|pick| pick.value == *value)
        .map(|row| IndexPath::default().row(row))
}

/// The Appearance page.
pub(in crate::pages::settings) struct AppearancePage {
    /// `settings.toml`.
    settings: Entity<SharedSettings>,
    selects: AppearanceSelects,
    /// The setting a search found, marked in the page.
    found: Entity<FoundState>,
    _changes: Subscription,
}

/// The page's selects: they follow `settings.toml` as it changes and write a choice through
/// [`SharedSettings`].
struct AppearanceSelects {
    text_size: PickState<u8>,
    code_font: FontState,
    /// The code fonts the select was last given.
    code_fonts: Vec<Pick<Option<String>>>,
    language: Entity<SelectState<SearchableVec<SharedString>>>,
    _subscriptions: [Subscription; 3],
}

/// The code fonts `shared` offers now, and whether the installed families are among them (found
/// already): never looked for here.
fn code_fonts_of(shared: &Entity<SharedSettings>, cx: &App) -> (Vec<Pick<Option<String>>>, bool) {
    let in_use = theme::code_font(cx);
    let shared = shared.read(cx);
    let chosen = shared.settings().appearance.code_font.as_deref();
    let installed = shared.found_monospace_families();
    (code_fonts(chosen, installed, &in_use), installed.is_some())
}

impl AppearancePage {
    /// The page of what `settings` say of the windows, the setting `found` says marked.
    pub(in crate::pages::settings) fn new(
        settings: Entity<SharedSettings>,
        found: Entity<FoundState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _changes: cx.observe_in(&settings, window, |page, settings, window, cx| {
                page.selects.follow(&settings, window, cx);
                cx.notify();
            }),
            selects: AppearanceSelects::new(&settings, window, cx),
            settings,
            found,
        }
    }
}

impl AppearanceSelects {
    /// The selects as `shared` says. The code font's choices are
    /// the installed monospace families: looked for (once for the app) as its picker first opens,
    /// a loading row while they come; at once if they were found already.
    fn new(shared: &Entity<SharedSettings>, window: &mut Window, cx: &mut Context<AppearancePage>) -> Self {
        let appearance = shared.read(cx).settings().appearance.clone();
        let sizes = text_sizes();
        let size_row = row_of(&sizes, &appearance.text_size);
        let text_size = cx.new(|cx| SelectState::new(SearchableVec::new(sizes), size_row, window, cx));
        let (code_fonts, found) = code_fonts_of(shared, cx);
        let font_row = row_of(&code_fonts, &appearance.code_font);
        let code_font = cx.new(|cx| {
            let mut state = LazySelectState::new(
                SearchableVec::new(code_fonts.clone()),
                text("settings.appearance.code_font.looking"),
                window,
                cx,
                |options, window, cx| {
                    SelectState::new(options, font_row, window, cx)
                        // Machines have dozens of fonts.
                        .searchable(true)
                },
            );
            if found {
                state.set_options(SearchableVec::new(code_fonts.clone()), window, cx);
            }
            state
        });
        let fonts_wanted = {
            let shared = shared.clone();
            cx.subscribe_in(
                &code_font,
                window,
                move |page: &mut AppearancePage, _, event: &LazySelectEvent, window, cx| {
                    if *event != LazySelectEvent::Load {
                        return;
                    }
                    // Found already, they are given now; else once found (`follow`).
                    shared.update(cx, |shared, cx| {
                        shared.monospace_families(cx);
                    });
                    page.selects.follow(&shared, window, cx);
                },
            )
        };
        let language = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(vec![text("settings.appearance.language.value")]),
                Some(IndexPath::default()),
                window,
                cx,
            )
        });
        let size_chosen = {
            let shared = shared.clone();
            cx.subscribe_in(
                &text_size,
                window,
                move |_, _, event: &SelectEvent<SearchableVec<Pick<u8>>>, window, cx| {
                    if let SelectEvent::Confirm(Some(size)) = event {
                        let size = *size;
                        change(&shared, |shared, cx| shared.set_text_size(size, cx), window, cx);
                    }
                },
            )
        };
        let font_chosen = {
            let shared = shared.clone();
            let select = code_font.read(cx).select().clone();
            cx.subscribe_in(
                &select,
                window,
                move |_, _, event: &SelectEvent<LazyOptions<SearchableVec<Pick<Option<String>>>>>, window, cx| {
                    if let SelectEvent::Confirm(Some(family)) = event {
                        let family = family.clone();
                        change(&shared, |shared, cx| shared.set_code_font(family, cx), window, cx);
                    }
                },
            )
        };
        Self {
            text_size,
            code_font,
            code_fonts,
            language,
            _subscriptions: [size_chosen, font_chosen, fonts_wanted],
        }
    }

    /// Takes the choices and the values `settings.toml` says now, when they changed.
    fn follow(&mut self, shared: &Entity<SharedSettings>, window: &mut Window, cx: &mut App) {
        let appearance = shared.read(cx).settings().appearance.clone();
        if self.text_size.read(cx).selected_value() != Some(&appearance.text_size) {
            let row = row_of(&text_sizes(), &appearance.text_size);
            self.text_size
                .update(cx, |state, cx| state.set_selected_index(row, window, cx));
        }
        // Until the installed families are found the choices are those the select was made
        // with: the bundled family and the one chosen then. A choice made since (in another
        // window) is among them, unless the families were found, and then they are given.
        let (fonts, found) = code_fonts_of(shared, cx);
        let lazy = self.code_font.read(cx);
        let give = found && (lazy.is_loading() || fonts != self.code_fonts);
        let select = lazy.select().clone();
        if give {
            self.code_fonts.clone_from(&fonts);
            self.code_font
                .update(cx, |state, cx| state.set_options(SearchableVec::new(fonts), window, cx));
        }
        if select.read(cx).selected_value() != Some(&appearance.code_font) {
            let row = row_of(&self.code_fonts, &appearance.code_font);
            select.update(cx, |state, cx| state.set_selected_index(row, window, cx));
        }
    }
}

const THEME: Setting = Setting::new(
    "appearance-theme-setting",
    "settings.appearance.theme",
    "settings.appearance.theme.words",
);
const TEXT_SIZE: Setting = Setting::new(
    "appearance-text-size",
    "settings.appearance.text_size",
    "settings.appearance.text_size.words",
);
const DENSITY: Setting = Setting::new(
    "appearance-density",
    "settings.appearance.density",
    "settings.appearance.density.words",
);
const CODE_FONT: Setting = Setting::new(
    "appearance-code-font",
    "settings.appearance.code_font",
    "settings.appearance.code_font.words",
);
const DISCUSSION_ORDER: Setting = Setting::new(
    "appearance-discussion-order",
    "settings.appearance.discussion_order",
    "settings.appearance.discussion_order.words",
);
const LANGUAGE: Setting = Setting::new(
    "appearance-language",
    "settings.appearance.language",
    "settings.appearance.language.words",
);
const MOTION: Setting = Setting::new(
    "appearance-motion",
    "settings.appearance.motion",
    "settings.appearance.motion.words",
);

/// The page's settings, in its order.
pub(in crate::pages::settings) const SETTINGS: [Setting; 7] =
    [THEME, TEXT_SIZE, DENSITY, CODE_FONT, DISCUSSION_ORDER, LANGUAGE, MOTION];

impl Render for AppearancePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (shared, selects, found) = (&self.settings, &self.selects, &self.found);
        let (appearance, order, refused) = {
            let shared = shared.read(cx);
            (
                shared.settings().appearance.clone(),
                shared.settings().discussion_order,
                file_refused("appearance-file-refused", shared.file()),
            )
        };
        frame(page(
            "appearance-page",
            text("settings.section.appearance"),
            found,
            refused.into_iter().chain([
                THEME.part(found, theme_section(shared, &appearance)).into_any_element(),
                layout_section(shared, &appearance, order, selects, found, cx),
                language_section(shared, selects, found, cx),
            ]),
        ))
    }
}

/// Makes `change` to the appearance as it is now, in every window, and writes it; a failed write is
/// told (a file this version may not write is said on the page already).
fn change(
    shared: &Entity<SharedSettings>,
    change: impl FnOnce(&mut SharedSettings, &mut Context<SharedSettings>) -> std::io::Result<()>,
    window: &mut Window,
    cx: &mut App,
) {
    let written = shared.update(cx, change);
    if let Err(error) = written
        && shared.read(cx).file().writable()
    {
        tracing::warn!("cannot write settings.toml: {error}");
        let said = rust_i18n::t!("settings.appearance.unwritten", error = error.to_string()).into_owned();
        push_notification(window, cx, Notification::new(AlertVariant::Destructive, said));
    }
}

/// System, Light and Dark, side by side, each a picture of the window in it: one is picked.
fn theme_section(shared: &Entity<SharedSettings>, appearance: &Appearance) -> AnyElement {
    let label = THEME.title();
    let cards = THEMES.into_iter().fold(
        RadioCards::new("appearance-themes", label.clone()),
        |cards, (_, id, mode)| {
            cards
                .card(RadioCard::new(text(&format!("settings.appearance.theme.{id}"))).preview(ThemePreview::new(mode)))
        },
    );
    let shared = shared.clone();
    form_section(
        "appearance-theme",
        label,
        cards
            .selected(THEMES.iter().position(|(theme, ..)| *theme == appearance.theme))
            .on_change(move |index, window, cx| {
                let theme = THEMES[*index].0;
                change(&shared, |shared, cx| shared.set_theme(theme, cx), window, cx);
            })
            .max_w(Width::Dialog),
    )
}

/// A select at the end of a settings row: small, as the mockup's menu triggers.
fn select<V: SearchableListItem + 'static>(
    id: &'static str,
    state: &Entity<SelectState<SearchableVec<V>>>,
    label: SharedString,
) -> Select<SearchableVec<V>> {
    Select::new(id, state, label).size(ControlSize::Sm)
}

/// A row's choice of `choices`, one pressed at a time, `current` pressed; pressing one sets it with
/// `set`.
fn choice<V: Copy + PartialEq + 'static>(
    id: &'static str,
    label: SharedString,
    choices: [(V, &'static str); 2],
    key: &'static str,
    current: V,
    shared: &Entity<SharedSettings>,
    set: fn(&mut SharedSettings, V, &mut Context<SharedSettings>) -> std::io::Result<()>,
) -> ToggleGroup {
    let shared = shared.clone();
    choices.into_iter().enumerate().fold(
        ToggleGroup::new(SharedString::from(format!("{id}-choice")), label)
            .single(true)
            .segmented(true)
            .outline(true)
            .on_click(move |pressed: &Vec<bool>, window, cx| {
                if let Some(at) = pressed.iter().position(|pressed| *pressed) {
                    let value = choices[at].0;
                    change(&shared, |shared, cx| set(shared, value, cx), window, cx);
                }
            }),
        |group, (index, (value, name))| {
            group.child(Toggle::new((id, index), text(&format!("{key}.{name}"))).checked(current == value))
        },
    )
}

/// The text size, the density (Comfortable or Compact), the code font and the order discussions
/// read in (newest or oldest first).
fn layout_section(
    shared: &Entity<SharedSettings>,
    appearance: &Appearance,
    discussion_order: DiscussionOrder,
    selects: &AppearanceSelects,
    found: &Entity<FoundState>,
    cx: &App,
) -> AnyElement {
    let title = DENSITY.title();
    let toggles = choice(
        "appearance-density",
        title,
        DENSITIES,
        "settings.appearance.density",
        appearance.density,
        shared,
        SharedSettings::set_density,
    );
    let order_title = DISCUSSION_ORDER.title();
    let order = choice(
        "appearance-discussion-order",
        order_title,
        ORDERS,
        "settings.appearance.discussion_order",
        discussion_order,
        shared,
        SharedSettings::set_discussion_order,
    );
    let text_size = TEXT_SIZE.title();
    let code_font = CODE_FONT.title();
    let rows = ItemGroup::new("appearance-layout-rows", text("settings.appearance.layout"))
        .item(
            TEXT_SIZE
                .row(found)
                .description(text("settings.appearance.text_size.description"))
                .action(select("appearance-text-size-select", &selects.text_size, text_size)),
        )
        .item(
            DENSITY
                .row(found)
                .description(text("settings.appearance.density.description"))
                .action(toggles),
        )
        .item(
            CODE_FONT
                .row(found)
                .description(text("settings.appearance.code_font.description"))
                .action(
                    Select::lazy("appearance-code-font-select", selects.code_font.read(cx), code_font)
                        .size(ControlSize::Sm),
                ),
        )
        .item(
            DISCUSSION_ORDER
                .row(found)
                .description(text("settings.appearance.discussion_order.description"))
                .action(order),
        );
    form_section(
        "appearance-layout",
        text("settings.appearance.layout"),
        surface("appearance-layout", text("settings.appearance.layout"), rows, cx),
    )
}

/// The language, English only for now: its select is off, the row saying more will come. Then
/// reduce motion, the system's until changed.
fn language_section(
    shared: &Entity<SharedSettings>,
    selects: &AppearanceSelects,
    found: &Entity<FoundState>,
    cx: &App,
) -> AnyElement {
    let language = LANGUAGE.title();
    let motion = MOTION.title();
    let shared = shared.clone();
    let rows = ItemGroup::new("appearance-language-rows", text("settings.appearance.languages"))
        .item(
            LANGUAGE
                .row(found)
                .description(text("settings.appearance.language.description"))
                .action(select("appearance-language-select", &selects.language, language).disabled(true)),
        )
        .item(
            MOTION
                .row(found)
                .description(text("settings.appearance.motion.description"))
                .action(
                    Switch::new("appearance-motion-switch", motion)
                        .label_hidden(true)
                        // What holds: the system's until chosen.
                        .checked(cx.reduce_motion())
                        .on_change(move |on, window, cx| {
                            let reduce = *on;
                            change(&shared, |shared, cx| shared.set_reduce_motion(reduce, cx), window, cx);
                        }),
                ),
        );
    form_section(
        "appearance-languages",
        text("settings.appearance.languages"),
        surface("appearance-languages", text("settings.appearance.languages"), rows, cx),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles<V>(picks: &[Pick<V>]) -> Vec<&str> {
        picks.iter().map(|pick| pick.title.as_ref()).collect()
    }

    #[test]
    fn the_text_sizes_are_around_the_default_which_says_so() {
        assert_eq!(
            titles(&text_sizes()),
            ["12", "13", "Default (14)", "15", "16", "17", "18"]
        );
    }

    #[test]
    fn the_code_fonts_are_the_bundled_one_then_the_installed_ones() {
        let bundled = "Bundled (JetBrains Mono)";
        let installed: Vec<SharedString> = vec!["Fira Code".into(), theme::MONO_FAMILY.into(), "Red Hat Mono".into()];
        assert_eq!(
            titles(&code_fonts(None, Some(&installed), theme::MONO_FAMILY)),
            [bundled, "Fira Code", "Red Hat Mono"],
            "the bundled family once"
        );
        assert_eq!(
            code_fonts(Some("Red Hat Mono"), Some(&installed), "Red Hat Mono").len(),
            3,
            "chosen and installed: listed once"
        );
        assert_eq!(
            titles(&code_fonts(Some("Gone Mono"), Some(&installed), theme::MONO_FAMILY)),
            [bundled, "Fira Code", "Red Hat Mono", "Gone Mono (not installed)"]
        );
        // While the families are looked for, the one in use is installed.
        assert_eq!(
            titles(&code_fonts(Some("Red Hat Mono"), None, "Red Hat Mono")),
            [bundled, "Red Hat Mono"]
        );
        assert_eq!(
            titles(&code_fonts(Some("Gone Mono"), None, theme::MONO_FAMILY)),
            [bundled, "Gone Mono (not installed)"]
        );
        assert_eq!(code_fonts(None, None, theme::MONO_FAMILY)[0].value, None);
    }
}
