//! Settings › Appearance.

use std::sync::Arc;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Pixels, Role, TestAppContext, Window};

use super::{choose_option, open_select, rem, select_value, settings_file, warned};
use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, click, close_window, main_window, open, open_appearance, painted, said_by,
    settings_row, setup, wait_until, write_agents,
};

/// Whether the theme in use is dark.
fn dark(cx: &mut TestAppContext) -> bool {
    use gpui_kit::component::ActiveTheme as _;
    cx.update(|cx| cx.theme().mode.is_dark())
}

/// The themes' cards, in order.
const THEMES: [&str; 3] = ["system", "light", "dark"];

/// The card of theme `id` (`system`, `light` or `dark`).
fn theme_card(id: &str) -> gpui_kit::ElementId {
    let index = THEMES.iter().position(|theme| *theme == id).expect("a theme");
    (gpui_kit::ElementId::from("appearance-themes"), index.to_string()).into()
}

/// The theme card picked, of System, Light and Dark.
fn theme_picked(window: &Window) -> Vec<bool> {
    THEMES
        .iter()
        .map(|id| window.find(theme_card(id)).selected() == Some(true))
        .collect()
}

/// Whether `window`'s last frame painted the theme's background somewhere.
fn paints_background(window: &Window, cx: &App) -> bool {
    use gargouille_ui::theme::ActiveColors as _;
    let background = gpui_kit::Background::from(cx.colors().background);
    window.painted_quads().iter().any(|quad| quad.background == background)
}

/// A second window, apart from the main one: painted in the theme's background.
struct Other;

impl gpui_kit::Render for Other {
    fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
        use gargouille_ui::theme::ActiveColors as _;
        use gpui_kit::{ParentElement as _, Styled as _};
        gpui_kit::div()
            .size_full()
            .bg(cx.colors().background)
            .child(gpui_kit::div().size_full())
    }
}

#[gpui_kit::test]
fn the_appearance_page_shows_what_settings_toml_says(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("settings.toml"),
        "version = 1\n\n[appearance]\ntheme = \"dark\"\ndensity = \"comfortable\"\ntext_size = 16\n\
         code_font = \"Gone Mono\"\nreduce_motion = true\n",
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    assert!(dark(cx), "applied at start");
    cx.update(|cx| {
        assert_eq!(
            gargouille_ui::theme::text_size(cx),
            Pixels::from(16.),
            "applied at start"
        );
        assert_eq!(
            gargouille_ui::theme::code_font(cx).as_ref(),
            gargouille_ui::theme::MONO_FAMILY,
            "a family not installed: the bundled one draws the code"
        );
        assert!(cx.reduce_motion(), "chosen in the file");
    });
    open_appearance(cx, window);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("appearance-page").role(), Some(Role::Region));
        assert_eq!(theme_picked(window), [false, false, true]);
        assert_eq!(window.find(theme_card("dark")).role(), Some(Role::RadioButton));
        assert_eq!(window.find(theme_card("dark")).label(), Some("Dark"));
        assert_eq!(window.find(("appearance-density", 0usize)).label(), Some("Comfortable"));
        assert_eq!(window.find(("appearance-density", 1usize)).label(), Some("Compact"));
        let pressed = |index: usize| window.find(("appearance-density", index)).checked() == Some(true);
        assert_eq!((pressed(0), pressed(1)), (true, false), "comfortable");
        let text_size = window.find("appearance-text-size-select");
        assert_eq!(text_size.label(), Some("Text size"));
        assert_eq!(text_size.value(), Some("16"));
        let code_font = window.find("appearance-code-font-select");
        assert_eq!(code_font.label(), Some("Code font"));
        assert_eq!(code_font.value(), Some("Gone Mono (not installed)"));
        let motion = window.find("appearance-motion-switch");
        assert_eq!(motion.label(), Some("Reduce motion"));
        assert_eq!(motion.checked(), Some(true));
        let language = window.find("appearance-language-select");
        assert_eq!(language.label(), Some("Language"));
        assert_eq!(language.disabled(), Some(true), "English only, for now");
        assert_eq!(language.value(), Some("Same as the system (English)"));
        assert_eq!(
            window.find("appearance-language").description(),
            Some("More languages will come."),
            "the reason, said with the row"
        );
        let text = painted(window);
        for said in [
            "Theme",
            "Text and layout",
            "Text size",
            "Everything scales with it.",
            "Compact fits more rows in the lists.",
            "Code font",
            "In diffs, terminals and code blocks.",
            "Language and motion",
            "More languages will come.",
            "Reduce motion",
            "Spinners and panels stop animating. Follows the system until changed.",
        ] {
            assert!(text.contains(said), "{said}: {text}");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_text_size_scales_every_window_at_once_and_is_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let root = dir.0.join("roots");
    std::fs::write(
        dir.0.join("settings.toml"),
        format!("version = 1\n\n[sessions]\nroot = {:?}\n", root.display().to_string()),
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, window);
    assert_eq!(rem(cx, window), Pixels::from(14.), "the default");
    let row = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find(settings_row("connections")).bounds().size.height
        })
        .unwrap()
    };
    let at_14 = row(cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            select_value(window, "appearance-text-size-select").as_deref(),
            Some("Default (14)")
        );
    })
    .unwrap();

    // The sizes in order, 12 to 18: two down from the default.
    choose_option(cx, window, "appearance-text-size-select", -2);
    assert_eq!(rem(cx, window), Pixels::from(12.), "applied at once");
    assert!(row(cx) < at_14, "the rows shrink with it");
    let file = settings_file(&dir);
    assert_eq!(file.appearance.text_size, 12);
    assert_eq!(file.sessions_root.as_deref(), Some(root.as_path()), "the rest stays");

    // A window opened later takes it too: the size is the app's.
    let opening =
        cx.update(|cx| gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |_, cx| cx.new(|_| Other)));
    cx.run_until_parked();
    let (later, _) = futures::FutureExt::now_or_never(opening)
        .expect("the window opened")
        .expect("a window opens");
    assert_eq!(rem(cx, later), Pixels::from(12.), "every window");

    // Back to the default: no key.
    choose_option(cx, window, "appearance-text-size-select", 2);
    assert_eq!(rem(cx, window), Pixels::from(14.));
    assert_eq!(row(cx), at_14);
    assert!(
        !std::fs::read_to_string(dir.0.join("settings.toml"))
            .unwrap()
            .contains("text_size"),
        "the default is no key"
    );
}

#[gpui_kit::test]
fn the_code_font_is_the_bundled_one_unless_chosen(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("settings.toml"),
        "version = 1\n\n[appearance]\ncode_font = \"Gone Mono\"\n",
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, window);
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            select_value(window, "appearance-code-font-select").as_deref(),
            Some("Gone Mono (not installed)")
        );
    })
    .unwrap();
    // Small, as the mockup draws them (`ControlSize::Sm`, as its menu triggers), at either density.
    for density in [1usize, 0] {
        click(cx, window, gpui_kit::ElementId::from(("appearance-density", density)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let small = gargouille_ui::tokens::ControlSize::Sm
                .height()
                .to_pixels(window.rem_size());
            for select in [
                "appearance-text-size-select",
                "appearance-code-font-select",
                "appearance-language-select",
            ] {
                assert_eq!(
                    window.find(select).bounds().size.height,
                    small,
                    "{select}, density {density}"
                );
            }
        })
        .unwrap();
    }
    click(cx, window, gpui_kit::ElementId::from(("appearance-density", 1usize)));
    // The bundled family comes first.
    choose_option(cx, window, "appearance-code-font-select", -1);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            select_value(window, "appearance-code-font-select").as_deref(),
            Some("Bundled (JetBrains Mono)")
        );
        assert_eq!(
            gargouille_ui::theme::code_font(cx).as_ref(),
            gargouille_ui::theme::MONO_FAMILY
        );
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.0.join("settings.toml")).unwrap(),
        "version = 1\n",
        "the bundled family is no key"
    );
    // Chosen once, a family not installed is no longer offered.
    open_select(cx, window, "appearance-code-font-select");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!painted(window).contains("Gone Mono"), "{}", painted(window));
    })
    .unwrap();
}

/// The loading row of the code font's picker, while the installed families are looked for.
fn fonts_loading(window: &Window) -> bool {
    window
        .find_all_by_role(Role::Status)
        .iter()
        .any(|status| status.label() == Some("Looking for fonts…"))
}

#[gpui_kit::test]
fn the_installed_fonts_are_looked_for_as_the_picker_opens_not_the_page(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("settings.toml"),
        "version = 1\n\n[appearance]\ncode_font = \"Gone Mono\"\n",
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, window);
    // All the page's work done: had it looked for the families, they would be found by now.
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            select_value(window, "appearance-code-font-select").as_deref(),
            Some("Gone Mono (not installed)"),
            "the choice shows before anything is looked for"
        );
        // Opened: the families are asked for only now, a loading row while they come.
        window
            .within("appearance-code-font-select".to_owned())
            .click("input", cx);
        window.render_frame(cx);
        assert!(fonts_loading(window), "looked for as it opens");
    })
    .unwrap();
    wait_until(cx, window, |window, _| !fonts_loading(window));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("appearance-code-font-select").expanded(),
            Some(true),
            "still open, the families in it"
        );
        window.press("escape", cx);
    })
    .unwrap();
    cx.run_until_parked();
    // Found once for the app: opening again asks for nothing, nothing to wait for.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .within("appearance-code-font-select".to_owned())
            .click("input", cx);
        window.render_frame(cx);
        assert_eq!(window.find("appearance-code-font-select").expanded(), Some(true));
        assert!(!fonts_loading(window), "found already");
    })
    .unwrap();
}

#[gpui_kit::test]
fn reduce_motion_follows_the_system_until_changed_and_is_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, window);
    let switch = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find("appearance-motion-switch").checked()
        })
        .unwrap()
    };
    // The tests' app reduces motion as a system would (`open_workspace`).
    assert_eq!(switch(cx), Some(true), "the system's");
    // The system allows motion again (what its reading does to the flag): the switch says so.
    cx.update(|cx| cx.set_reduce_motion(false));
    cx.run_until_parked();
    assert_eq!(switch(cx), Some(false), "followed");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("settings.toml")).unwrap_or_default(),
        "",
        "the system's is not written"
    );

    click(cx, window, "appearance-motion-switch");
    assert_eq!(switch(cx), Some(true));
    assert!(cx.update(|cx| cx.reduce_motion()), "applied at once");
    assert_eq!(
        settings_file(&dir).appearance.reduce_motion,
        Some(true),
        "kept, as chosen"
    );
    click(cx, window, "appearance-motion-switch");
    assert!(!cx.update(|cx| cx.reduce_motion()));
    assert_eq!(
        settings_file(&dir).appearance.reduce_motion,
        Some(false),
        "allowed is a choice too"
    );
}

#[gpui_kit::test]
fn choosing_dark_or_light_applies_to_every_open_window_and_is_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let root = dir.0.join("roots");
    std::fs::write(
        dir.0.join("settings.toml"),
        format!("version = 1\n\n[sessions]\nroot = {:?}\n", root.display().to_string()),
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    let other: AnyWindowHandle = cx.add_window(|_, _| Other).into();
    assert!(!dark(cx), "the desktop is light");
    open_appearance(cx, window);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(theme_picked(window), [true, false, false], "System, by default");
    })
    .unwrap();

    for (id, is_dark, picked) in [
        ("dark", true, [false, false, true]),
        ("light", false, [false, true, false]),
    ] {
        click(cx, window, theme_card(id));
        assert_eq!(dark(cx), is_dark, "{id}");
        // The other window is not drawn by the test: the frame is the one gpui drew itself,
        // the theme having refreshed every window.
        cx.run_until_parked();
        cx.update_window(other, |_, window, cx| {
            assert!(paints_background(window, cx), "{id}: every window repaints in it");
        })
        .unwrap();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(paints_background(window, cx), "{id}");
        })
        .unwrap();
        cx.update_window(window, |_, window, _| assert_eq!(theme_picked(window), picked))
            .unwrap();
        let file = settings_file(&dir);
        assert_eq!(
            file.appearance.theme,
            if is_dark {
                gargouille::config::app_settings::Theme::Dark
            } else {
                gargouille::config::app_settings::Theme::Light
            }
        );
        assert_eq!(file.sessions_root.as_deref(), Some(root.as_path()), "the rest stays");
    }
}

/// What a window's appearance observer is told when the desktop turns light or dark: gpui's test
/// platform has no public way to change a window's appearance.
fn desktop_turns(cx: &mut TestAppContext, appearance: gpui_kit::WindowAppearance) {
    cx.update(|cx| {
        let shared =
            gargouille::config::shared_settings::SharedSettings::global(cx).expect("installed with the window");
        shared.update(cx, |shared, cx| shared.desktop_changed(appearance, cx));
    });
    cx.run_until_parked();
}

/// The appearance Gargouille forces on the native windows (their title bar, on macOS); `None`:
/// the system's.
fn forced(cx: &mut TestAppContext) -> Option<gpui_kit::WindowAppearance> {
    cx.update(|cx| {
        gargouille::config::shared_settings::SharedSettings::global(cx)
            .expect("installed with the window")
            .read(cx)
            .forced_appearance()
    })
}

#[gpui_kit::test]
fn the_system_theme_follows_the_desktop_while_the_app_runs(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    assert!(!dark(cx));
    assert_eq!(forced(cx), None, "System forces nothing");
    desktop_turns(cx, gpui_kit::WindowAppearance::Dark);
    assert!(dark(cx), "System follows the desktop");
    desktop_turns(cx, gpui_kit::WindowAppearance::Light);
    assert!(!dark(cx));

    // Chosen, Light stays whatever the windows say, and the native windows are light too.
    open_appearance(cx, window);
    click(cx, window, theme_card("light"));
    assert_eq!(forced(cx), Some(gpui_kit::WindowAppearance::Light));
    desktop_turns(cx, gpui_kit::WindowAppearance::Dark);
    assert!(!dark(cx), "chosen");
    click(cx, window, theme_card("dark"));
    assert!(dark(cx));
    assert_eq!(forced(cx), Some(gpui_kit::WindowAppearance::Dark));

    // Back to System: nothing forced, and the desktop's as the platform says it now (light, on
    // the test platform).
    click(cx, window, theme_card("system"));
    assert_eq!(forced(cx), None);
    assert!(!dark(cx), "the platform's desktop");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("settings.toml")).unwrap(),
        "version = 1\n",
        "System is the default: no key"
    );
}

#[gpui_kit::test]
fn the_system_theme_is_the_desktops_again_when_the_window_opens_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("notifications.toml"),
        "version = 1\non_close = \"keep-running\"\n",
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    desktop_turns(cx, gpui_kit::WindowAppearance::Dark);
    assert!(dark(cx));

    // Closed to the tray: no window says the desktop turned light meanwhile.
    assert!(close_window(cx, window), "kept running");
    assert_eq!(main_window(cx), None);
    cx.update(gargouille::reopen);
    cx.run_until_parked();
    assert!(main_window(cx).is_some(), "open again");
    assert!(!dark(cx), "the new window's appearance (light, on the test platform)");
}

#[gpui_kit::test]
fn a_forced_theme_holds_for_a_window_opened_later(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("notifications.toml"),
        "version = 1\non_close = \"keep-running\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.0.join("settings.toml"),
        "version = 1\n\n[appearance]\ntheme = \"dark\"\n",
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    assert!(dark(cx));
    assert_eq!(forced(cx), Some(gpui_kit::WindowAppearance::Dark), "set at start");
    assert!(close_window(cx, window), "kept running");
    cx.update(gargouille::reopen);
    cx.run_until_parked();
    assert!(main_window(cx).is_some(), "open again");
    assert!(dark(cx), "a light window does not undo the chosen theme");
    assert_eq!(forced(cx), Some(gpui_kit::WindowAppearance::Dark));
}

#[gpui_kit::test]
fn changing_the_sessions_root_keeps_the_appearance(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, window);
    click(cx, window, theme_card("dark"));
    click(cx, window, settings_row("agents"));
    wait_until(cx, window, |window, _| window.try_find("sessions-root").is_some());
    click(cx, window, "sessions-root-edit");
    let root = dir.0.join("elsewhere");
    cx.update_window(window, |_, window, cx| {
        window.click("sessions-root-input", cx);
        window.press(&format!("{SECONDARY}-a"), cx);
        window.input(&root.display().to_string(), cx);
    })
    .unwrap();
    click(cx, window, gpui_kit::ElementId::from(("dialog-action", 1usize)));
    let file = settings_file(&dir);
    assert_eq!(file.sessions_root.as_deref(), Some(root.as_path()));
    assert_eq!(
        file.appearance.theme,
        gargouille::config::app_settings::Theme::Dark,
        "kept"
    );
}

#[gpui_kit::test]
fn the_density_changes_the_rows_height_and_is_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, window);
    let row_height = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find(settings_row("connections")).bounds().size.height
        })
        .unwrap()
    };
    let compact = row_height(cx);
    click(cx, window, gpui_kit::ElementId::from(("appearance-density", 0usize)));
    let comfortable = row_height(cx);
    assert!(comfortable > compact, "{comfortable:?} > {compact:?}");
    assert_eq!(
        settings_file(&dir).appearance.density,
        gargouille::config::app_settings::Density::Comfortable
    );
    click(cx, window, gpui_kit::ElementId::from(("appearance-density", 1usize)));
    assert_eq!(row_height(cx), compact);
    assert_eq!(
        settings_file(&dir).appearance.density,
        gargouille::config::app_settings::Density::Compact
    );
}

#[gpui_kit::test]
fn a_newer_settings_toml_is_left_as_it_is_and_a_change_holds_until_quitting(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let newer = "version = 99\n\n[appearance]\ntheme = \"sepia\"\n";
    std::fs::write(dir.0.join("settings.toml"), newer).unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, window);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("appearance-file-refused").role(), Some(Role::Alert));
        let said = said_by(window, "appearance-file-refused").unwrap_or_default();
        assert!(
            said.contains(&dir.0.join("settings.toml").display().to_string()),
            "{said}"
        );
        assert!(said.contains("newer Gargouille"), "{said}");
        assert_eq!(theme_picked(window), [true, false, false], "the defaults");
    })
    .unwrap();
    click(cx, window, theme_card("dark"));
    assert!(dark(cx), "it holds");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("settings.toml")).unwrap(),
        newer,
        "never written over"
    );
}

#[gpui_kit::test]
fn a_settings_toml_it_cannot_read_says_why_on_both_its_pages(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let typo = "version = 1\n\n[appearance]\ntheme = \"drak\"\n";
    std::fs::write(dir.0.join("settings.toml"), typo).unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    let path = dir.0.join("settings.toml").display().to_string();
    open_appearance(cx, window);
    let on_appearance = warned(cx, window, "appearance-file-refused").expect("a warning");
    assert!(on_appearance.contains(&path), "{on_appearance}");
    assert!(on_appearance.contains("drak"), "what is wrong: {on_appearance}");
    assert!(!on_appearance.contains("newer"), "{on_appearance}");
    click(cx, window, settings_row("agents"));
    wait_until(cx, window, |window, _| window.try_find("sessions-root").is_some());
    let on_agents = warned(cx, window, "sessions-file-refused").expect("a warning");
    assert_eq!(on_agents, on_appearance, "one message for one file");
    assert_eq!(std::fs::read_to_string(dir.0.join("settings.toml")).unwrap(), typo);
}
