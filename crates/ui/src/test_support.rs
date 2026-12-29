//! Renders stories offscreen and compares them with reviewed golden images
//! ([docs/testing.md](https://github.com/gargouille-dev/gargouille/blob/main/docs/testing.md)).
//!
//! Offscreen rendering needs GPUI's headless renderer: WGPU on Linux (Mesa's lavapipe in CI).

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Context, HeadlessAppContext, Render, Window, div};
use image::{Rgba, RgbaImage};

use crate::stories::Story;
use crate::tokens::Space;

/// An app with a real offscreen renderer, the bundled font and no motion.
///
/// # Panics
///
/// When the bundled font cannot be loaded.
#[must_use]
pub fn headless_app() -> HeadlessAppContext {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|cx| {
        crate::theme::register_fonts(cx).expect("the bundled fonts load");
        gpui_kit::init(cx);
        crate::stories::bind_keys(cx);
        cx.set_reduce_motion(true);
    });
    cx
}

/// Draws `story` in `mode` at its size, in its settings ([`appearance`](crate::stories::appearance)), the pointer on the element it names
/// ([`pointer`](crate::stories::pointer)), past the tooltip delay if it says so, and returns the
/// pixels. With reduced motion, unless the story is [`moving`](crate::stories::moving): then
/// with motion on, captured [`MOVING_FOR`](crate::stories::MOVING_FOR) after it opens.
///
/// # Errors
///
/// When the window cannot be opened or the renderer is missing.
pub fn render_story(cx: &mut HeadlessAppContext, story: &Story, mode: ThemeMode) -> anyhow::Result<RgbaImage> {
    let moving = crate::stories::moving(story.name);
    let size = cx.update(|cx| {
        crate::stories::appearance(story.name).apply(cx);
        crate::theme::set_mode(mode, cx);
        cx.set_reduce_motion(!moving);
        // At the default text size: a window keeps its size when the text size changes.
        story
            .size
            .map(|length| length.to_pixels(crate::tokens::base_font_size()))
    });
    let render = story.render;
    // In a Base `Root`, as `gpui_kit::open_window` opens a window: synchronously here.
    let handle: gpui_kit::AnyWindowHandle = cx
        .open_window(size, move |window, cx| {
            let view = cx.new(|_| StoryView { render });
            cx.new(|cx| gpui_kit::base::Root::new(view, window, cx))
        })?
        .into();
    cx.run_until_parked();
    if let Some(pointer) = crate::stories::pointer(story.name) {
        cx.update_window(handle, |_, window, cx| {
            let position = window.find(pointer.element()).bounds().center();
            window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: gpui_kit::Modifiers::default(),
                }),
                cx,
            );
        })?;
        if pointer.rest == crate::stories::Rest::PastTooltipDelay {
            // The fake clock reaches the delay: the tooltip's timer fires.
            let delay = cx.update(|cx| gpui_kit::base::TooltipDefaults::global(cx).show_delay());
            cx.advance_clock(delay);
        }
        if pointer.rest == crate::stories::Rest::Click {
            click(cx, handle, pointer.element())?;
        }
        cx.run_until_parked();
    }
    if moving {
        cx.advance_clock(crate::stories::MOVING_FOR);
        cx.run_until_parked();
        // No frame loop draws it again: the frame it is at, drawn.
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
    }
    let image = cx.capture_screenshot(handle);
    cx.update_window(handle, |_, window, _| window.remove_window())?;
    image
}

/// Clicks `element` in the window, then takes the pointer to its corner, so that nothing is hovered.
fn click(
    cx: &mut HeadlessAppContext,
    handle: gpui_kit::AnyWindowHandle,
    element: gpui_kit::ElementId,
) -> anyhow::Result<()> {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
    let position = cx.update_window(handle, |_, window, _| window.find(element).bounds().center())?;
    let events = [
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..MouseDownEvent::default()
        }),
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..MouseUpEvent::default()
        }),
        PlatformInput::MouseMove(MouseMoveEvent::default()),
    ];
    for event in events {
        cx.update_window(handle, |_, window, cx| window.dispatch_event(event, cx))?;
        cx.run_until_parked();
    }
    Ok(())
}

struct StoryView {
    render: fn(&mut Window, &mut gpui_kit::App) -> gpui_kit::AnyElement,
}

impl Render for StoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The rem of a window under gpui-kit's `Root`, which a story has no need of.
        window.set_rem_size(cx.theme().font_size);
        let theme = cx.theme();
        div()
            .size_full()
            .p(Space::Sm)
            .bg(theme.background)
            .text_color(theme.foreground)
            .child((self.render)(window, cx))
    }
}

/// How far an image may drift from its golden before the test fails.
#[derive(Debug, Clone, Copy)]
pub struct Tolerance {
    /// Largest difference allowed on one channel of one pixel (0–255).
    pub per_channel: u8,
    /// How many pixels may exceed `per_channel`.
    pub max_pixels: usize,
}

/// Golden images in one directory; what was rendered and the differences go to another.
#[derive(Debug)]
pub struct Goldens {
    dir: PathBuf,
    out: PathBuf,
    tolerance: Tolerance,
}

/// An image that does not match its golden.
#[derive(Debug)]
pub enum Mismatch {
    /// There is no golden yet.
    Missing,
    /// The sizes differ.
    Size {
        /// The golden's size.
        golden: (u32, u32),
        /// The rendered size.
        actual: (u32, u32),
    },
    /// Too many pixels differ.
    Pixels {
        /// Pixels beyond the per-channel tolerance.
        differing: usize,
        /// The largest channel difference found.
        max_delta: u8,
    },
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "no golden image yet"),
            Self::Size { golden, actual } => write!(f, "size {actual:?}, golden is {golden:?}"),
            Self::Pixels { differing, max_delta } => {
                write!(f, "{differing} pixels differ (largest channel difference {max_delta})")
            }
        }
    }
}

impl Goldens {
    /// Goldens in `dir`; on a mismatch, the rendered image goes to `out/actual/<name>.png` and the
    /// difference (differing pixels in red) to `out/diff/<name>.png`.
    pub fn new(dir: impl Into<PathBuf>, out: impl Into<PathBuf>, tolerance: Tolerance) -> Self {
        Self {
            dir: dir.into(),
            out: out.into(),
            tolerance,
        }
    }

    /// Compares `image` with the golden `name`.
    ///
    /// # Errors
    ///
    /// A [`Mismatch`], after writing the rendered image (and the difference, when there is a
    /// golden) under the output directory; or an I/O error.
    pub fn check(&self, name: &str, image: &RgbaImage) -> anyhow::Result<Result<(), Mismatch>> {
        let golden_path = self.dir.join(format!("{name}.png"));
        let outcome = if golden_path.exists() {
            let golden = image::open(&golden_path)?.into_rgba8();
            compare(&golden, image, self.tolerance).map_err(|(mismatch, diff)| {
                if let Some(diff) = diff {
                    save(&self.out.join("diff"), name, &diff);
                }
                mismatch
            })
        } else {
            Err(Mismatch::Missing)
        };
        if outcome.is_err() {
            save(&self.out.join("actual"), name, image);
        }
        Ok(outcome)
    }
}

fn save(dir: &Path, name: &str, image: &RgbaImage) {
    let path = dir.join(format!("{name}.png"));
    if let Err(error) = fs::create_dir_all(dir)
        .map_err(anyhow::Error::from)
        .and_then(|()| Ok(image.save(&path)?))
    {
        eprintln!("could not write {}: {error}", path.display());
    }
}

/// `Ok` within tolerance; otherwise the mismatch and, for same-size images, a difference image.
fn compare(golden: &RgbaImage, actual: &RgbaImage, tolerance: Tolerance) -> Result<(), (Mismatch, Option<RgbaImage>)> {
    if golden.dimensions() != actual.dimensions() {
        let mismatch = Mismatch::Size {
            golden: golden.dimensions(),
            actual: actual.dimensions(),
        };
        return Err((mismatch, None));
    }
    let mut diff = RgbaImage::new(actual.width(), actual.height());
    let mut differing = 0;
    let mut max_delta = 0;
    for ((expected, got), out) in golden.pixels().zip(actual.pixels()).zip(diff.pixels_mut()) {
        let delta = expected
            .0
            .iter()
            .zip(got.0)
            .map(|(a, b)| a.abs_diff(b))
            .max()
            .unwrap_or(0);
        max_delta = max_delta.max(delta);
        if delta > tolerance.per_channel {
            differing += 1;
            *out = Rgba([255, 0, 0, 255]);
        } else {
            let [r, g, b, _] = got.0;
            *out = Rgba([r / 4, g / 4, b / 4, 255]);
        }
    }
    if differing > tolerance.max_pixels {
        return Err((Mismatch::Pixels { differing, max_delta }, Some(diff)));
    }
    Ok(())
}

/// Presses `key` on the focused element as a hand does: on a window drawn since the focus last
/// moved, down, then up, then lets the window settle. gpui clicks the focused control as Enter or
/// Space comes up, so a test that sends only the key down never sees what a real press does.
///
/// # Panics
///
/// If `key` is not a keystroke ("enter", "space", "ctrl-a").
pub fn press(cx: &mut gpui_kit::VisualTestContext, key: &'static str) {
    cx.update(gpui_kit::test::TestWindowExt::render_frame);
    let keystroke = gpui_kit::Keystroke::parse(key).expect("a keystroke");
    cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    cx.run_until_parked();
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXACT: Tolerance = Tolerance {
        per_channel: 0,
        max_pixels: 0,
    };

    fn filled(width: u32, height: u32, value: u8) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba([value, value, value, 255]))
    }

    #[test]
    fn identical_images_match() {
        assert!(compare(&filled(4, 4, 10), &filled(4, 4, 10), EXACT).is_ok());
    }

    #[test]
    fn a_difference_within_the_channel_tolerance_matches() {
        let tolerance = Tolerance {
            per_channel: 2,
            max_pixels: 0,
        };
        assert!(compare(&filled(4, 4, 10), &filled(4, 4, 12), tolerance).is_ok());
    }

    #[test]
    fn differing_pixels_are_counted_and_drawn_in_red() {
        let golden = filled(4, 4, 10);
        let mut actual = golden.clone();
        actual.put_pixel(1, 2, Rgba([200, 10, 10, 255]));
        let Err((Mismatch::Pixels { differing, max_delta }, Some(diff))) = compare(&golden, &actual, EXACT) else {
            panic!("a changed pixel must not match");
        };
        assert_eq!((differing, max_delta), (1, 190));
        assert_eq!(diff.get_pixel(1, 2), &Rgba([255, 0, 0, 255]));
        assert_ne!(diff.get_pixel(0, 0), &Rgba([255, 0, 0, 255]));
    }

    #[test]
    fn a_few_differing_pixels_are_allowed_up_to_the_limit() {
        let golden = filled(4, 4, 10);
        let mut actual = golden.clone();
        actual.put_pixel(0, 0, Rgba([0, 0, 0, 255]));
        let tolerance = Tolerance {
            per_channel: 0,
            max_pixels: 1,
        };
        assert!(compare(&golden, &actual, tolerance).is_ok());
    }

    #[test]
    fn a_size_change_is_a_mismatch() {
        let result = compare(&filled(4, 4, 10), &filled(4, 5, 10), EXACT);
        assert!(matches!(result, Err((Mismatch::Size { .. }, None))));
    }
}
