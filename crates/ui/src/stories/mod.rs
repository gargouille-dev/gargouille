//! Every component state, rendered at a fixed size: the gallery shows them, and the visual tests
//! compare them with reviewed images, light and dark.
//!
//! Every component has at least one story, and so do the tokens (`tests::every_component_has_a_story`).

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, FontWeight, Rems, Size, Window, div, rems, size};

use crate::Label;
use crate::tokens::{Radius, Space, Typography, TypographyExt as _};

mod actions;
mod appearance;
mod background_mode;
mod command_palette;
mod commit_picker;
mod composer_items;
mod display;
mod editors;
mod fake;
mod file_tree;
mod finish_review;
mod forms;
mod found;
mod frame;
mod image_preview;
mod item_panel;
mod item_rows;
mod items;
mod large_dialog;
mod live;
mod navigation;
mod overlays;
mod panel;
mod review;
mod review_diff;
mod search_list;
mod session_setting;
mod session_start;
mod settings;
mod stack;
mod subagents;
mod tokio_8870;
mod tree;
mod views;

/// One state of one component.
#[derive(Debug, Clone, Copy)]
pub struct Story {
    /// The component or token it shows, by its type name.
    pub component: &'static str,
    /// Unique, kebab-case: it names the story's image in the visual tests.
    pub name: &'static str,
    /// The area the story is drawn in, padding included ([`Space::Sm`] on each side).
    pub size: Size<Rems>,
    /// Draws the story.
    pub render: fn(&mut Window, &mut App) -> AnyElement,
}

/// Where the pointer rests while a story is captured: on an element, at its centre.
#[derive(Debug, Clone, Copy)]
pub struct Pointer {
    /// The element's id.
    pub id: &'static str,
    /// A part of it, its id `(id, part)`: a button a component draws; a part of that part with a
    /// second, `((id, part), inner)`: a collapsible's band in a card. Empty: the element itself.
    pub parts: &'static [&'static str],
    /// How long it rests there.
    pub rest: Rest,
}

impl Pointer {
    /// The id of the element it rests on.
    #[must_use]
    pub fn element(&self) -> ElementId {
        self.parts
            .iter()
            .fold(ElementId::from(self.id), |id, part| (id, *part).into())
    }
}

/// How long the pointer rests before a story is captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rest {
    /// Until what shows on hover is drawn.
    Hover,
    /// Past the tooltip delay: the tooltip shows.
    PastTooltipDelay,
    /// Until it clicked, then left: what the element opens (a menu) shows, as it opens for a user.
    Click,
}

/// The stories drawn with the pointer resting on an element, over what shows on hover, past
/// the tooltip delay, or after a click. Every other story has the pointer outside.
const POINTERS: &[(&str, Pointer)] = &[
    (
        "session-start-a-first-time",
        Pointer {
            id: "start-where",
            parts: &[],
            rest: Rest::Click,
        },
    ),
    (
        "session-start-a-where",
        Pointer {
            id: "start-where",
            parts: &[],
            rest: Rest::Click,
        },
    ),
    (
        "session-start-a-access",
        Pointer {
            id: "start-access",
            parts: &[],
            rest: Rest::Click,
        },
    ),
    (
        "session-start-a-agents",
        Pointer {
            id: "start-agent",
            parts: &[],
            rest: Rest::Click,
        },
    ),
    (
        "session-start-a-gateway-menu",
        Pointer {
            id: "start-where",
            parts: &[],
            rest: Rest::Click,
        },
    ),
    (
        "subagent-list-long-plan",
        Pointer {
            id: "sub-busy-1",
            parts: &["plan"],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "subagent-list-plan",
        Pointer {
            id: "sub-fixtures",
            parts: &["plan"],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "work-cards-open",
        Pointer {
            id: "sub-fixtures",
            parts: &[],
            rest: Rest::Hover,
        },
    ),
    (
        "subagent-list-hover",
        Pointer {
            id: "sub-fixtures",
            parts: &[],
            rest: Rest::Hover,
        },
    ),
    (
        "background-tasks-hover",
        Pointer {
            id: "background",
            parts: &["strip", "band"],
            rest: Rest::Hover,
        },
    ),
    (
        "tree-long-label",
        Pointer {
            id: "tree-long",
            parts: &["long"],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "tab-status",
        Pointer {
            id: "sessions-tab-2",
            parts: &[],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "conversation-start-settings-disabled",
        Pointer {
            id: "start-worktree",
            parts: &[],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "composer-progress-stop",
        Pointer {
            id: "composer-progress-stop",
            parts: &["stop"],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "list-box-scrollbar-hover",
        Pointer {
            id: "scrollbar-probe",
            parts: &[],
            rest: Rest::Hover,
        },
    ),
    (
        "linked-items-hover",
        Pointer {
            id: "hover-20063",
            parts: &[],
            rest: Rest::Hover,
        },
    ),
    (
        "item-header-state-tooltip",
        Pointer {
            id: "header-pr-state",
            parts: &[],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "item-header-long-reference-tooltip",
        Pointer {
            id: "long-margin",
            parts: &["reference"],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "comment-long-author",
        Pointer {
            id: "long-open",
            parts: &[],
            rest: Rest::Hover,
        },
    ),
    (
        "linked-items-long",
        Pointer {
            id: "long-1633",
            parts: &[],
            rest: Rest::Hover,
        },
    ),
    (
        "stack-chip-card",
        Pointer {
            id: "stack-card",
            parts: &["chip"],
            rest: Rest::PastTooltipDelay,
        },
    ),
    (
        "panel-header-collapse-shortcut",
        Pointer {
            id: "collapse-keys",
            parts: &["collapse"],
            rest: Rest::PastTooltipDelay,
        },
    ),
];

/// Where the pointer rests while the story `name` is captured, if anywhere.
#[must_use]
pub fn pointer(name: &str) -> Option<Pointer> {
    POINTERS
        .iter()
        .find_map(|(story, pointer)| (*story == name).then_some(*pointer))
}

/// The stories drawn with motion on ([`App::reduce_motion`] off), [`MOVING_FOR`] after they
/// open: a spinner turned. Every other story is drawn with reduced motion: what moves holds still,
/// a transition at its end. Each draws what the story named without `-moving` does, so the two
/// images show what reducing motion changes.
const MOVING: &[&str] = &["spinners-moving"];

/// How long a [`moving`] story runs before it is captured: past every entrance of the kit
/// (gpui-kit's longest, a notification's, takes 0.4 s), and where a spinner looks turned. Its
/// `Loader` has 8 rays, so a turn of a whole eighth (as at 1 s: 1.25 turns of 0.8 s, eased to
/// 0.125) looks still; at 0.94 s it is 0.175 into a turn, eased to about a sixteenth, between
/// two rays.
pub const MOVING_FOR: std::time::Duration = std::time::Duration::from_millis(940);

/// Whether the story `name` is drawn with motion on.
#[must_use]
pub fn moving(name: &str) -> bool {
    MOVING.contains(&name)
}

/// The user's appearance settings a story is drawn in. Every story is drawn in the defaults but
/// a few, which show a setting ([`appearance()`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Appearance {
    /// The code font ([`set_code_font`](crate::theme::set_code_font)); the bundled one when
    /// `None`.
    pub code_font: Option<&'static str>,
    /// The text size in pixels ([`set_text_size`](crate::theme::set_text_size)); 14 when `None`.
    pub text_size: Option<f32>,
}

impl Appearance {
    /// Sets these settings, the defaults for those it leaves `None`: the next story drawn is in
    /// them.
    pub fn apply(self, cx: &mut App) {
        crate::theme::set_code_font(self.code_font.unwrap_or(crate::theme::MONO_FAMILY), cx);
        let text_size = self.text_size.map_or_else(crate::tokens::base_font_size, gpui_kit::px);
        crate::theme::set_text_size(text_size, cx);
    }
}

/// The stories drawn in other settings than the defaults.
const APPEARANCES: &[(&str, Appearance)] = &[
    (
        "code-font-changed",
        Appearance {
            // A bundled family, so the image is the same on every machine: the setting takes any
            // installed family; the app offers the monospace ones (`theme::monospace_families`).
            code_font: Some(crate::theme::FAMILY),
            text_size: None,
        },
    ),
    ("text-size-12", text_size(12.)),
    ("text-size-14", text_size(14.)),
    ("text-size-16", text_size(16.)),
    ("text-size-18", text_size(18.)),
    ("text-size-form-12", text_size(12.)),
    ("text-size-form-16", text_size(16.)),
    ("text-size-form-18", text_size(18.)),
    ("text-size-list-12", text_size(12.)),
    ("text-size-list-16", text_size(16.)),
    ("text-size-list-18", text_size(18.)),
];

/// The defaults, but body text of `size` pixels.
const fn text_size(size: f32) -> Appearance {
    Appearance {
        code_font: None,
        text_size: Some(size),
    }
}

/// The settings the story `name` is drawn in.
#[must_use]
pub fn appearance(name: &str) -> Appearance {
    APPEARANCES
        .iter()
        .find_map(|(story, appearance)| (*story == name).then_some(*appearance))
        .unwrap_or_default()
}

/// Binds the keys the stories show, once for the app that draws them (the visual tests, the
/// gallery): a story's render changes nothing in the app.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([gpui_kit::KeyBinding::new(
        "ctrl-b",
        navigation::HidePanel,
        Some(navigation::STORY_KEYS),
    )]);
}

/// All stories, in the order the gallery shows them.
#[must_use]
pub fn stories() -> Vec<Story> {
    let mut stories = foundations();
    stories.extend(appearance::stories());
    stories.extend(actions::stories());
    stories.extend(display::stories());
    stories.extend(forms::stories());
    stories.extend(editors::stories());
    stories.extend(overlays::stories());
    stories.extend(image_preview::stories());
    stories.extend(large_dialog::stories());
    stories.extend(navigation::stories());
    stories.extend(tree::stories());
    stories.extend(found::stories());
    stories.extend(items::stories());
    stories.extend(composer_items::stories());
    stories.extend(item_rows::stories());
    stories.extend(stack::stories());
    stories.extend(panel::stories());
    stories.extend(frame::stories());
    stories.extend(item_panel::stories());
    stories.extend(settings::stories());
    stories.extend(subagents::stories());
    stories.extend(views::stories());
    stories.extend(file_tree::stories());
    stories.extend(search_list::stories());
    stories.extend(command_palette::stories());
    stories.extend(session_setting::stories());
    stories.extend(session_start::stories());
    stories.extend(commit_picker::stories());
    stories.extend(finish_review::stories());
    stories.extend(review_diff::stories());
    stories.extend(review::stories());
    stories.extend(background_mode::stories());
    stories
}

/// The tokens.
fn foundations() -> Vec<Story> {
    vec![
        Story {
            component: "Space",
            name: "space-scale",
            size: size(rems(16.), rems(14.)),
            render: space_scale,
        },
        Story {
            component: "Typography",
            name: "typography-scale",
            size: size(rems(36.), rems(22.)),
            render: typography_scale,
        },
        Story {
            component: "Island",
            name: "islands",
            size: size(rems(30.), rems(12.)),
            render: islands,
        },
        Story {
            component: "Radius",
            name: "radius-scale",
            size: size(rems(26.), rems(5.)),
            render: radius_scale,
        },
    ]
}

const SPACES: [(Space, &str); 7] = [
    (Space::Xxs, "xxs"),
    (Space::Xs, "xs"),
    (Space::Sm, "sm"),
    (Space::Md, "md"),
    (Space::Lg, "lg"),
    (Space::Xl, "xl"),
    (Space::Xxl, "xxl"),
];

fn space_scale(_: &mut Window, cx: &mut App) -> AnyElement {
    let color = cx.theme().primary;
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .children(SPACES.map(|(space, name)| {
            div()
                .flex()
                .items_center()
                .gap(Space::Md)
                .child(div().w(Space::Xxl).child(Label::secondary(name).id(name)))
                .child(div().w(space).h(Space::Md).bg(color))
        }))
        .into_any_element()
}

fn typography_scale(_: &mut Window, cx: &mut App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let steps = [
        (Typography::Xl, FontWeight::SEMIBOLD, "Xl semibold: a page title"),
        (
            Typography::Lg,
            FontWeight::SEMIBOLD,
            "Lg semibold: a panel or dialog title",
        ),
        (Typography::Md, FontWeight::SEMIBOLD, "Md semibold: a section title"),
        (
            Typography::Md,
            FontWeight::NORMAL,
            "Md: body text, the base size of the interface",
        ),
        (Typography::Sm, FontWeight::MEDIUM, "Sm medium: a label above a field"),
        (
            Typography::Sm,
            FontWeight::NORMAL,
            "Sm: secondary text, who, when and where from",
        ),
        (
            Typography::Xs,
            FontWeight::NORMAL,
            "Xs: counts and the smallest captions",
        ),
        (
            Typography::Mono,
            FontWeight::NORMAL,
            "Mono: acme/widget#42 · Ctrl+K · 1f3a9c2",
        ),
    ];
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .children(steps.map(|(step, weight, text)| {
            // The code font is the user's: `Label::code` follows it.
            let label = if step == Typography::Mono {
                Label::code(text)
            } else {
                Label::new(text).typography(step)
            };
            label
                .font_weight(weight)
                .when(step == Typography::Sm && weight == FontWeight::NORMAL, |label| {
                    label.text_color(muted)
                })
        }))
        .into_any_element()
}

fn islands(_: &mut Window, cx: &mut App) -> AnyElement {
    // The canvas behind the islands, as the window draws it.
    let canvas = crate::theme::ActiveSurfaces::surfaces(cx).canvas;
    div()
        .size_full()
        .flex()
        .gap(Space::Xs)
        .p(Space::Xs)
        .bg(canvas)
        .child(
            crate::Island::new("list", "List")
                .w(rems(10.))
                .p(Space::Md)
                .child("A list"),
        )
        .child(
            crate::Island::new("item", "Item")
                .flex_1()
                .p(Space::Md)
                .child("What it opens"),
        )
        .into_any_element()
}

fn radius_scale(_: &mut Window, cx: &mut App) -> AnyElement {
    let radii = [
        (Radius::Sm, "sm"),
        (Radius::Md, "md"),
        (Radius::Lg, "lg"),
        (Radius::Xl, "xl"),
        (Radius::Full, "full"),
    ];
    let theme = cx.theme();
    let (fill, border) = (theme.secondary, theme.border);
    div()
        .flex()
        .gap(Space::Lg)
        .children(radii.map(|(radius, name)| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(Space::Xs)
                .child(
                    div()
                        .size(Space::Xxl)
                        .bg(fill)
                        .border_1()
                        .border_color(border)
                        .rounded(radius.get(cx)),
                )
                .child(Label::secondary(name).id(name))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashSet};

    use super::*;

    #[test]
    fn every_appearance_is_on_a_story() {
        let names: Vec<&str> = stories().iter().map(|story| story.name).collect();
        for (story, _) in APPEARANCES {
            assert!(names.contains(story), "no story {story}");
        }
    }

    #[test]
    fn every_pointer_is_on_a_story() {
        let names: Vec<&str> = stories().iter().map(|story| story.name).collect();
        for (story, _) in POINTERS {
            assert!(names.contains(story), "no story {story}");
        }
    }

    #[test]
    fn a_pointer_rests_on_a_part_of_a_part() {
        let pointer = Pointer {
            id: "background",
            parts: &["strip", "band"],
            rest: Rest::Hover,
        };
        let band: ElementId = (ElementId::from((ElementId::from("background"), "strip")), "band").into();
        assert_eq!(pointer.element(), band);
        let whole = Pointer {
            id: "background",
            parts: &[],
            rest: Rest::Hover,
        };
        assert_eq!(whole.element(), ElementId::from("background"));
    }

    #[test]
    fn every_moving_story_has_a_still_twin() {
        let all = stories();
        for name in MOVING {
            let moving = all.iter().find(|story| story.name == *name);
            let moving = moving.unwrap_or_else(|| panic!("no story {name}"));
            let still = name.strip_suffix("-moving").expect("named …-moving");
            let still = all.iter().find(|story| story.name == still);
            let still = still.unwrap_or_else(|| panic!("no story beside {name}"));
            assert_eq!(moving.size, still.size, "{name}: the same size as {}", still.name);
        }
    }

    /// What has stories besides the elements: the tokens, the menu every menu is built from, and
    /// what opens over the window.
    const TOKENS: [&str; 11] = [
        "Space",
        "Typography",
        "Radius",
        "Menu",
        "Dialog",
        "AlertDialog",
        "Sheet",
        "ImagePreview",
        "LargeDialog",
        "Notification",
        "Mockup",
    ];

    /// The type names of the components: the structs deriving `IntoElement` under `src/`.
    fn components() -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut files = Vec::new();
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).expect("src/ is readable") {
                let path = entry.expect("src/ is readable").path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    files.push(path);
                }
            }
        }
        for path in files {
            let text = std::fs::read_to_string(&path).expect("a source file is readable");
            let mut derives_element = false;
            for line in text.lines().map(str::trim) {
                if line.starts_with("#[derive(") {
                    derives_element = line.contains("IntoElement");
                } else if let Some(rest) = line.strip_prefix("pub struct ") {
                    if derives_element {
                        let name = rest.split(|c: char| !c.is_alphanumeric() && c != '_').next();
                        names.extend(name.map(str::to_owned));
                    }
                    derives_element = false;
                } else if !line.starts_with("#[") && !line.starts_with("///") {
                    derives_element = false;
                }
            }
        }
        names
    }

    #[test]
    fn every_component_has_a_story() {
        let components = components();
        assert!(
            components.contains("ItemRow"),
            "the scan finds the components: {components:?}"
        );
        let shown: BTreeSet<String> = stories().iter().map(|story| story.component.to_owned()).collect();
        let missing: Vec<_> = components.difference(&shown).collect();
        assert!(missing.is_empty(), "components without a story: {missing:?}");
        let unknown: Vec<_> = shown
            .iter()
            .filter(|name| !components.contains(*name) && !TOKENS.contains(&name.as_str()))
            .collect();
        assert!(unknown.is_empty(), "stories of no component or token: {unknown:?}");
    }

    #[test]
    fn names_are_unique_and_kebab_case() {
        let stories = stories();
        let names: HashSet<_> = stories.iter().map(|story| story.name).collect();
        assert_eq!(names.len(), stories.len(), "a story name is used twice");
        for name in names {
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{name} is not kebab-case"
            );
        }
    }
}
