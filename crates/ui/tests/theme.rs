//! The theme's colours by role: the theme's own, following its mode.

use gargouille_ui::theme::{
    ActiveColors as _, MAX_TEXT_SIZE, MIN_TEXT_SIZE, ThemeMode, set_mode, set_text_size, text_size,
};
use gpui_kit::Pixels;
use gpui_kit::TestAppContext;
use gpui_kit::component::ActiveTheme as _;

#[gpui_kit::test]
fn the_colours_are_the_themes_and_follow_its_mode(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        set_mode(ThemeMode::Light, cx);
        let light = cx.colors();
        assert_eq!(light.danger, cx.theme().danger);
        assert_eq!(light.background, cx.theme().background);
        set_mode(ThemeMode::Dark, cx);
        let dark = cx.colors();
        assert_eq!(dark.foreground, cx.theme().foreground);
        assert_ne!(dark, light, "the dark mode's own");
        assert_ne!(dark.background, light.background);
    });
}

/// `value` pixels, as the theme holds them.
fn px(value: f32) -> Pixels {
    Pixels::from(value)
}

#[gpui_kit::test]
fn the_text_size_scales_the_rem_and_the_code_font_and_outlives_a_mode_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        set_mode(ThemeMode::Light, cx);
        // The defaults, exactly as before the setting existed.
        let sizes = |cx: &gpui_kit::App| {
            let theme = cx.theme();
            (theme.font_size, theme.mono_font_size, theme.radius, theme.radius_lg)
        };
        assert_eq!(text_size(cx), px(14.));
        assert_eq!(sizes(cx), (px(14.), px(13.), px(4.), px(8.)));
        set_text_size(px(18.), cx);
        assert_eq!(text_size(cx), px(18.));
        let (font, mono, radius, radius_lg) = sizes(cx);
        assert_eq!(font, px(18.));
        assert!(
            (f32::from(mono) - 13. * 18. / 14.).abs() < 0.001,
            "the code font scales: {mono:?}"
        );
        // gpui-kit draws some controls in pixels: its radii stay (`theme::set_text_size`).
        assert_eq!((radius, radius_lg), (px(4.), px(8.)), "gpui-kit's radii stay");
        set_mode(ThemeMode::Dark, cx);
        assert_eq!(cx.theme().font_size, px(18.), "a theme change keeps it");
        set_text_size(px(100.), cx);
        assert_eq!(text_size(cx), px(MAX_TEXT_SIZE));
        set_text_size(px(1.), cx);
        assert_eq!(text_size(cx), px(MIN_TEXT_SIZE));
        set_text_size(px(f32::NAN), cx);
        assert_eq!(text_size(cx), px(14.), "not a number: the default");
        set_text_size(px(14.), cx);
        assert_eq!(sizes(cx), (px(14.), px(13.), px(4.), px(8.)), "back to the defaults");
    });
}

#[gpui_kit::test]
fn the_focus_ring_is_a_soft_accent_in_both_modes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            set_mode(mode, cx);
            let theme = cx.theme();
            // gpui-kit draws it as a focused control's border and, at half strength, a band
            // outside it: in the full accent, that read as a double border (#500).
            let from_background = |color: gpui_kit::Hsla| (color.l - theme.background.l).abs();
            assert!(
                from_background(theme.ring) < from_background(theme.primary),
                "{mode:?}: the ring is softer than the accent"
            );
            assert!(
                (theme.ring.h - theme.primary.h).abs() < 0.02,
                "{mode:?}: the ring is the accent's hue"
            );
            assert!(
                from_background(theme.ring) > from_background(theme.input),
                "{mode:?}: the ring still stands out from a field's border at rest"
            );
        }
    });
}

/// WCAG 2's contrast ratio between two opaque colours.
fn contrast(a: gpui_kit::Rgba, b: gpui_kit::Rgba) -> f32 {
    let channel = |value: f32| {
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance =
        |color: gpui_kit::Rgba| 0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b);
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color` at `alpha` over the opaque `under`.
fn over(under: gpui_kit::Rgba, color: gpui_kit::Hsla, alpha: f32) -> gpui_kit::Rgba {
    let color = gpui_kit::Rgba::from(color);
    let mix = |under: f32, color: f32| under * (1. - alpha) + color * alpha;
    gpui_kit::Rgba {
        r: mix(under.r, color.r),
        g: mix(under.g, color.g),
        b: mix(under.b, color.b),
        a: 1.,
    }
}

#[gpui_kit::test]
fn highlighted_code_reads_on_every_background_it_is_drawn_on(cx: &mut TestAppContext) {
    use gargouille_ui::theme::ActiveSurfaces as _;
    cx.update(|cx| {
        gpui_kit::init(cx);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            set_mode(mode, cx);
            let theme = cx.theme();
            let island = gpui_kit::Rgba::from(theme.background);
            // gpui-kit's diff: a changed line in its side's status colour at 12%, the words
            // changed in it at 30% more; a code block in Markdown: the inline surface.
            let added = over(island, theme.success, 0.12);
            let removed = over(island, theme.danger, 0.12);
            let backgrounds = [
                ("plain", island),
                ("code block", gpui_kit::Rgba::from(cx.surfaces().inline)),
                ("added", added),
                ("removed", removed),
                ("added words", over(added, theme.success, 0.3)),
                ("removed words", over(removed, theme.danger, 0.3)),
            ];
            let syntax = &theme.highlight_theme.style.syntax;
            let names = serde_json::to_value(syntax).expect("the syntax colours serialise");
            let names = names.as_object().expect("the syntax colours are a map");
            let colours: Vec<(String, gpui_kit::Hsla)> = names
                .keys()
                .filter_map(|name| Some((name.clone(), syntax.style(name)?.color?)))
                .chain([("foreground".to_owned(), theme.foreground)])
                .collect();
            assert!(colours.len() > 10, "{mode:?}: the theme sets its own syntax colours");
            for (name, colour) in &colours {
                for (background_name, background) in backgrounds {
                    let ratio = contrast(gpui_kit::Rgba::from(*colour), background);
                    assert!(
                        ratio >= 4.5,
                        "{mode:?}: {name} on {background_name} is {ratio:.2}:1, under 4.5:1"
                    );
                }
            }
            let comment = syntax
                .style("comment")
                .and_then(|style| style.color)
                .expect("comments have a colour");
            assert!(
                contrast(comment.into(), island) < contrast(theme.foreground.into(), island),
                "{mode:?}: comments are quieter than the code"
            );
        }
    });
}

#[gpui_kit::test]
fn a_tables_head_reads_on_its_own_surface(cx: &mut TestAppContext) {
    use gargouille_ui::theme::ActiveSurfaces as _;
    cx.update(|cx| {
        gpui_kit::init(cx);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            set_mode(mode, cx);
            let theme = cx.theme();
            // A Markdown table's head: the inline surface, as a code block, its words muted.
            assert_eq!(theme.table_head, cx.surfaces().inline, "{mode:?}: the head's surface");
            assert_eq!(
                theme.table_head_foreground, theme.muted_foreground,
                "{mode:?}: the head's words"
            );
            let ratio = contrast(theme.table_head_foreground.into(), theme.table_head.into());
            assert!(ratio >= 4.5, "{mode:?}: the head reads at {ratio:.2}:1, under 4.5:1");
        }
    });
}

/// What an item's chip says its link points at: small muted words, on the chip and under the
/// pointer.
#[gpui_kit::test]
fn a_chips_muted_words_read_on_it_and_on_its_hover(cx: &mut TestAppContext) {
    use gargouille_ui::theme::ActiveSurfaces as _;
    cx.update(|cx| {
        gpui_kit::init(cx);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            set_mode(mode, cx);
            let (words, island) = (cx.theme().muted_foreground, cx.theme().background.into());
            for (name, surface) in [("at rest", cx.surfaces().inline), ("hovered", cx.theme().list_hover)] {
                let ratio = contrast(words.into(), over(island, surface, surface.a));
                assert!(ratio >= 4.5, "{mode:?}: {name}, {ratio:.2}:1 is under 4.5:1");
            }
        }
    });
}

/// gpui-kit's default theme gives a description list's names the text's colour (since 1.1, when
/// its key started to be read): ours keeps them muted, on a table head's surface when bordered.
#[gpui_kit::test]
fn a_description_lists_names_are_muted_as_a_tables_head(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            set_mode(mode, cx);
            let theme = cx.theme();
            assert_eq!(
                theme.description_list_label_foreground, theme.muted_foreground,
                "{mode:?}: the names' colour"
            );
            assert_eq!(
                theme.description_list_label, theme.table_head,
                "{mode:?}: a bordered list's name cells"
            );
        }
    });
}

/// The app may not import gpui-kit's components (`cargo xtask check-ui`): it names the mode the
/// theme and the theme's picture take through `gargouille_ui::theme` (#754).
#[gpui_kit::test]
fn the_app_names_the_mode_through_the_kit(cx: &mut TestAppContext) {
    let mode: gargouille_ui::theme::ThemeMode = gargouille_ui::theme::ThemeMode::Dark;
    let _picture = gargouille_ui::ThemePreview::new(Some(mode));
    cx.update(|cx| {
        gpui_kit::init(cx);
        set_mode(mode, cx);
        assert!(cx.theme().mode.is_dark(), "the mode set through the kit's name");
    });
}

/// The app reaches the reduced-motion setting through `gargouille_ui::theme` too (#754): the
/// three names compile from there. What a re-read does is gpui-base's (a no-op under the test
/// scheduler), not the kit's to test.
#[gpui_kit::test]
fn the_reduce_motion_names_are_the_kits(cx: &mut TestAppContext) {
    use gargouille_ui::theme::{ReduceMotionPreference, apply_system_reduce_motion, set_reduce_motion_preference};
    cx.update(|cx| {
        gpui_kit::init(cx);
        set_reduce_motion_preference(ReduceMotionPreference::System, cx);
        apply_system_reduce_motion(cx);
    });
}

#[gpui_kit::test]
fn text_reads_on_what_was_pointed_at(cx: &mut TestAppContext) {
    use gargouille_ui::theme::ActiveSurfaces as _;
    cx.update(|cx| {
        gpui_kit::init(cx);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            set_mode(mode, cx);
            let theme = cx.theme();
            let (island, pointed) = (theme.background.into(), cx.surfaces().pointed.into());
            for (name, colour) in [
                ("foreground", theme.foreground),
                ("muted", theme.muted_foreground),
                ("link", theme.link),
            ] {
                let ratio = contrast(colour.into(), pointed);
                assert!(ratio >= 4.5, "{mode:?}: {name} is {ratio:.2}:1, under 4.5:1");
            }
            let selected = contrast(theme.list_active.into(), island);
            let tint = contrast(pointed, island);
            assert!(tint > 1.05, "{mode:?}: the tint is seen ({tint:.2}:1)");
            assert!(tint < selected, "{mode:?}: quieter than a selection");
        }
    });
}
