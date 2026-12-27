//! A Markdown's images, drawn through a loader its owner gives: the image once it is here, as
//! wide as it is or as its author asked and never wider than its column, its aspect kept; its
//! alt text, muted, while it loads, with an icon and why when it can't be had; its pixels asked for
//! only near the screen, for the size it draws at; a link the loader opens; and, with no
//! loader, its alt text as before. Nothing is fetched: the loader here is a fake, its images a
//! sample file.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gargouille_ui::tokens::Width;
use gargouille_ui::{ImageLoad, ImageLoader, ImagesFrom, Markdown};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    App, Bounds, Context, DevicePixels, Entity, Pixels, RenderImage, Role, SharedUri, Size, TestAppContext,
    VisualTestContext, Window, div,
};

/// The sample screenshot: 192 × 128.
const SHOT: &[u8] = include_bytes!("../assets/samples/screenshot.png");

/// An image's address, as GitHub gives an attachment.
const URL: &str = "https://github.com/user-attachments/assets/shot";

/// A loader as a test drives it: each address loading until the test says otherwise.
#[derive(Default)]
struct Fake {
    images: Mutex<HashMap<String, ImageLoad>>,
    /// The pixels of every image that is ready, once here.
    pixels: Mutex<Option<Arc<RenderImage>>>,
    /// The pixels asked for: the image, and the size on the screen.
    drawn: Mutex<Vec<(String, (i32, i32))>>,
    asked: Mutex<Vec<String>>,
    opened: Mutex<Vec<String>>,
    /// The places in the text of those opened.
    places: Mutex<Vec<usize>>,
}

impl Fake {
    fn set(&self, url: &str, load: ImageLoad) {
        self.images.lock().expect("images").insert(url.to_owned(), load);
    }

    fn opened(&self) -> Vec<String> {
        self.opened.lock().expect("opened").clone()
    }
}

impl ImageLoader for Fake {
    fn image(&self, url: &SharedUri, _: &mut Window, _: &mut App) -> ImageLoad {
        self.asked.lock().expect("asked").push(url.to_string());
        self.images
            .lock()
            .expect("images")
            .get(url.as_ref())
            .cloned()
            .unwrap_or(ImageLoad::Loading("Loading image".into()))
    }

    fn pixels(
        &self,
        url: &SharedUri,
        size: Size<DevicePixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Arc<RenderImage>> {
        self.drawn
            .lock()
            .expect("drawn")
            .push((url.to_string(), (size.width.into(), size.height.into())));
        self.pixels.lock().expect("pixels").clone()
    }

    fn open(&self, url: &SharedUri, place: usize, _: &mut Window, _: &mut App) {
        self.places.lock().expect("places").push(place);
        self.opened.lock().expect("opened").push(url.to_string());
    }
}

/// A text drawn as `Markdown` in a column, its images through `loader` if any.
struct Text {
    source: String,
    width: Width,
    loader: Option<Arc<Fake>>,
}

impl Render for Text {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = Markdown::new("text", self.source.clone());
        let text = match &self.loader {
            Some(loader) => text.images(loader.clone()),
            None => text,
        };
        div().w(self.width).child(text)
    }
}

/// The sample screenshot arrives at [`URL`]: the loader draws the window again, as a real one
/// does.
fn arrives(fake: &Fake, view: &Entity<Text>, cx: &mut VisualTestContext) {
    let shot = shot(cx);
    fake.set(URL, ImageLoad::Ready(shot.size(0)));
    *fake.pixels.lock().expect("pixels") = Some(shot);
    view.update(cx, |_, cx| cx.notify());
}

/// The sample screenshot, decoded.
fn shot(cx: &mut VisualTestContext) -> Arc<RenderImage> {
    cx.update(|_, cx| {
        gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, SHOT.to_vec())
            .to_image_data(cx.svg_renderer())
            .expect("a PNG")
    })
}

/// `text` in a column `width` wide, under gpui-kit's `Root` (which keeps only the last frame's
/// texts), its images through `loader`.
fn open<'a>(
    text: &str,
    width: Width,
    loader: Option<Arc<Fake>>,
    cx: &'a mut TestAppContext,
) -> (Entity<Text>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let text = text.to_owned();
    let view = std::rc::Rc::new(std::cell::RefCell::new(None));
    let made = view.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let text = cx.new(|_| Text {
            source: text,
            width,
            loader,
        });
        *made.borrow_mut() = Some(text.clone());
        gpui_kit::base::Root::new(text, window, cx)
    });
    let view = view.borrow_mut().take().expect("the view");
    (view, cx)
}

/// The texts drawn in the window.
fn painted(window: &Window) -> Vec<String> {
    gpui_kit::base::test_support::texts(window)
        .iter()
        .map(|text| text.text().to_owned())
        .collect()
}

/// The images drawn: the links to them whose words are not shown instead, their names and
/// bounds (a link is as big as its image).
fn images(cx: &mut VisualTestContext) -> Vec<(String, Bounds<Pixels>)> {
    cx.update(|window, cx| {
        window.render_frame(cx);
        let painted = painted(window);
        window
            .find_all_by_role(Role::Link)
            .iter()
            .map(|link| (link.label().unwrap_or_default().to_owned(), link.bounds()))
            .filter(|(name, _)| !painted.contains(name))
            .collect()
    })
}

/// The size of `bounds`, in pixels, rounded to a hundredth.
fn size(bounds: Bounds<Pixels>) -> (f32, f32) {
    let round = |pixels: Pixels| (f32::from(pixels) * 100.).round() / 100.;
    (round(bounds.size.width), round(bounds.size.height))
}

/// `text` with the sample screenshot loaded at [`URL`], in a column `width` wide: its images.
fn loaded(text: &str, width: Width, cx: &mut TestAppContext) -> Vec<(String, (f32, f32))> {
    let fake = Arc::new(Fake::default());
    let (view, cx) = open(text, width, Some(fake.clone()), cx);
    arrives(&fake, &view, cx);
    images(cx)
        .into_iter()
        .map(|(name, bounds)| (name, size(bounds)))
        .collect()
}

#[gpui_kit::test]
fn an_attachment_draws_as_wide_as_it_is_named_by_its_alt_text(cx: &mut TestAppContext) {
    let shown = loaded(
        &format!("Before\n\n<img alt=\"Screenshot\" src=\"{URL}\" />\n\nAfter"),
        Width::Reading,
        cx,
    );
    assert_eq!(shown, [("Screenshot".to_owned(), (192., 128.))]);
}

#[gpui_kit::test]
fn the_tag_is_not_shown_and_the_image_is_a_link(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    let (view, cx) = open(
        &format!("<img alt=\"Screenshot\" src=\"{URL}\">"),
        Width::Reading,
        Some(fake.clone()),
        cx,
    );
    arrives(&fake, &view, cx);
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !painted(window).iter().any(|text| text.contains("<img")),
            "{:?}",
            painted(window)
        );
        let links = window.find_all_by_role(Role::Link);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].label(), Some("Screenshot"));
    });
}

#[gpui_kit::test]
fn an_image_wider_than_its_column_fits_it_its_aspect_kept(cx: &mut TestAppContext) {
    let shown = loaded(&format!("![Screenshot]({URL})"), Width::RowBrief, cx);
    assert_eq!(shown, [("Screenshot".to_owned(), (120., 80.))]);
    let shown = loaded(
        &format!("<img width=\"1000\" alt=\"Wide\" src=\"{URL}\">"),
        Width::RowBrief,
        cx,
    );
    assert_eq!(shown, [("Wide".to_owned(), (120., 80.))], "however wide it asks to be");
}

#[gpui_kit::test]
fn a_width_hint_is_honoured(cx: &mut TestAppContext) {
    let shown = loaded(
        &format!("<img width=\"96\" alt=\"a\" src=\"{URL}\">"),
        Width::Reading,
        cx,
    );
    assert_eq!(shown, [("a".to_owned(), (96., 64.))]);
}

#[gpui_kit::test]
fn a_height_hint_is_honoured(cx: &mut TestAppContext) {
    let shown = loaded(
        &format!("<img height=\"32\" alt=\"a\" src=\"{URL}\">"),
        Width::Reading,
        cx,
    );
    assert_eq!(shown, [("a".to_owned(), (48., 32.))]);
}

#[gpui_kit::test]
fn both_hints_make_a_box_the_image_fits_in(cx: &mut TestAppContext) {
    let shown = loaded(
        &format!("<img width=\"96\" height=\"96\" alt=\"a\" src=\"{URL}\">"),
        Width::Reading,
        cx,
    );
    assert_eq!(shown, [("a".to_owned(), (96., 64.))]);
}

#[gpui_kit::test]
fn a_share_of_the_column_is_honoured(cx: &mut TestAppContext) {
    let shown = loaded(
        &format!("<img width=\"50%\" alt=\"a\" src=\"{URL}\">"),
        Width::Reading,
        cx,
    );
    assert_eq!(shown, [("a".to_owned(), (380., 253.5))]);
}

#[gpui_kit::test]
#[expect(clippy::disallowed_methods, reason = "a text size the user chose, in pixels")]
fn an_image_grows_with_the_text_size(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    let (view, cx) = open(&format!("![a]({URL})"), Width::Reading, Some(fake.clone()), cx);
    arrives(&fake, &view, cx);
    cx.update(|_, cx| gargouille_ui::theme::set_text_size(gpui_kit::px(18.), cx));
    let shown = images(cx);
    // 192 × 128 at 18 / 14, laid out on half pixels.
    assert_eq!(size(shown[0].1), (247., 164.5), "as a page zoomed");
}

#[gpui_kit::test]
fn an_image_among_words_is_a_line_tall(cx: &mut TestAppContext) {
    let shown = loaded(&format!("Before ![a]({URL}) after"), Width::Reading, cx);
    // The text's line is 23 pixels tall.
    assert_eq!(shown, [("a".to_owned(), (34.5, 23.))]);
}

#[gpui_kit::test]
fn an_image_alone_on_its_line_is_a_block(cx: &mut TestAppContext) {
    let shown = loaded(
        &format!("The button overflows:\n<img alt=\"a\" src=\"{URL}\">\nSee?"),
        Width::Reading,
        cx,
    );
    assert_eq!(shown, [("a".to_owned(), (192., 128.))]);
}

#[gpui_kit::test]
fn while_it_loads_its_alt_text_shows_then_the_image(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    let (view, cx) = open(
        &format!("![The overflowing button]({URL})"),
        Width::Reading,
        Some(fake.clone()),
        cx,
    );
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(painted(window).iter().any(|text| text == "The overflowing button"));
        let links = window.find_all_by_role(Role::Link);
        assert_eq!(links.len(), 1, "a link already");
        assert_eq!(links[0].label(), Some("The overflowing button"));
    });
    // The loader has it, and draws the window again.
    arrives(&fake, &view, cx);
    assert_eq!(images(cx).len(), 1, "its words gone, the image there");
}

#[gpui_kit::test]
fn while_it_loads_a_block_keeps_the_room_its_author_gave(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    let (_, cx) = open(
        &format!("<img width=\"96\" height=\"64\" alt=\"a\" src=\"{URL}\">"),
        Width::Reading,
        Some(fake),
        cx,
    );
    cx.update(|window, cx| {
        window.render_frame(cx);
        let link = window.find_all_by_role(Role::Link);
        assert_eq!(size(link[0].bounds()), (96., 64.));
    });
}

#[gpui_kit::test]
fn an_image_that_cant_be_had_says_why_beside_its_alt_text(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    fake.set(URL, ImageLoad::Failed("Too large to show".into()));
    let (_, cx) = open(
        &format!("![The overflowing button]({URL})"),
        Width::Reading,
        Some(fake),
        cx,
    );
    cx.update(|window, cx| {
        window.render_frame(cx);
        let painted = painted(window);
        for said in ["The overflowing button", "Too large to show"] {
            assert!(painted.iter().any(|text| text == said), "{said}: {painted:?}");
        }
        assert_eq!(
            window.find_all_by_role(Role::Link)[0].label(),
            Some("The overflowing button · Too large to show")
        );
    });
}

#[gpui_kit::test]
fn an_image_that_does_not_show_never_shows_its_address(cx: &mut TestAppContext) {
    for load in [
        ImageLoad::Loading("In words".into()),
        ImageLoad::Waiting("In words".into()),
        ImageLoad::Failed("In words".into()),
    ] {
        // Alone, among words, and in a table's cell.
        for text in [
            format!("![]({URL})"),
            format!("See ![]({URL}) here"),
            format!("| | Light |\n|---|---|\n| After | ![]({URL}) |"),
        ] {
            let fake = Arc::new(Fake::default());
            fake.set(URL, load.clone());
            let (_, cx) = open(&text, Width::Reading, Some(fake), &mut *cx);
            cx.update(|window, cx| {
                window.render_frame(cx);
                let painted = painted(window).join(" ");
                assert!(painted.contains("In words"), "{load:?}, {text}: {painted}");
                assert!(!painted.contains("github.com"), "{load:?}, {text}: {painted}");
                let icons = window.find_all_by_role(Role::Image);
                let noted = !matches!(load, ImageLoad::Loading(_));
                if !text.starts_with('!') {
                    assert_eq!(icons.len(), usize::from(noted), "{load:?}, {text}");
                }
            });
        }
    }
}

#[gpui_kit::test]
fn its_pixels_are_asked_for_the_size_it_draws_at(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    // A 5K screenshot in a narrow column.
    fake.set(URL, ImageLoad::Ready(gpui_kit::size(5120.into(), 2816.into())));
    let (_, cx) = open(&format!("![a]({URL})"), Width::RowBrief, Some(fake.clone()), cx);
    let scale = cx.update(|window, cx| {
        window.render_frame(cx);
        window.scale_factor()
    });
    let shown = images(cx);
    assert_eq!(size(shown[0].1), (120., 66.), "laid out before its pixels are here");
    let drawn = fake.drawn.lock().expect("drawn").clone();
    #[expect(clippy::cast_possible_truncation, reason = "a small size")]
    let on_screen = ((120. * scale).ceil() as i32, (66. * scale).ceil() as i32);
    assert!(
        !drawn.is_empty() && drawn.iter().all(|asked| *asked == (URL.to_owned(), on_screen)),
        "{drawn:?}"
    );
}

#[gpui_kit::test]
fn an_image_far_below_the_screen_is_laid_out_and_its_pixels_not_asked_for(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    let far = "https://github.com/user-attachments/assets/far";
    for url in [URL, far] {
        fake.set(url, ImageLoad::Ready(gpui_kit::size(192.into(), 128.into())));
    }
    let between = "A paragraph.\n\n".repeat(400);
    let (_, cx) = open(
        &format!("![near]({URL})\n\n{between}![far]({far})"),
        Width::Reading,
        Some(fake.clone()),
        cx,
    );
    assert_eq!(images(cx).len(), 2, "both laid out");
    let drawn = fake.drawn.lock().expect("drawn").clone();
    assert!(drawn.iter().any(|(url, _)| url == URL));
    assert!(!drawn.iter().any(|(url, _)| url == far));
}

#[gpui_kit::test]
fn a_click_or_enter_opens_it_through_the_loader(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    let (view, cx) = open(&format!("![a]({URL})"), Width::Reading, Some(fake.clone()), cx);
    arrives(&fake, &view, cx);
    let link = cx.update(|window, cx| {
        window.render_frame(cx);
        window.find_all_by_role(Role::Link)[0]
            .path()
            .last()
            .cloned()
            .expect("an id")
    });
    cx.update(|window, cx| window.click(link.clone(), cx));
    cx.run_until_parked();
    assert_eq!(fake.opened(), [URL]);
    // What it opens keeps the focus it takes: the press starts no selection, which would give the
    // text the focus.
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(link.clone()).focused(), Some(true), "not the text");
        window.blur(cx);
    });
    // From the keyboard: a tab stop, Enter opens it, Space doesn't (it scrolls).
    cx.simulate_keystrokes("tab");
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(link.clone()).focused(), Some(true), "a tab stop");
    });
    press(cx, "space");
    assert_eq!(fake.opened(), [URL], "Space scrolls");
    press(cx, "enter");
    assert_eq!(fake.opened(), [URL, URL]);
}

#[gpui_kit::test]
fn without_a_loader_an_image_is_its_alt_text_as_before(cx: &mut TestAppContext) {
    let (_, cx) = open(
        &format!("![The overflowing button]({URL})\n\n<img alt=\"Screenshot\" src=\"{URL}\">"),
        Width::Reading,
        None,
        cx,
    );
    cx.update(|window, cx| {
        window.render_frame(cx);
        let painted = painted(window);
        assert!(
            painted.iter().any(|text| text == "The overflowing button"),
            "{painted:?}"
        );
        assert!(painted.iter().any(|text| text == "Screenshot"), "{painted:?}");
        assert!(!painted.iter().any(|text| text.contains("<img")), "{painted:?}");
    });
}

#[gpui_kit::test]
fn an_image_off_the_web_is_never_asked_for(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    let (_, cx) = open(
        "![a pixel](data:image/svg+xml;base64,PHN2Zz4=) <img src=x onerror=alert(1)> ![b](file:///etc/passwd)",
        Width::Reading,
        Some(fake.clone()),
        cx,
    );
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find_all_by_role(Role::Link).is_empty(), "no link to any");
        let painted = painted(window).join(" ");
        assert!(
            painted.contains("a pixel") && painted.contains("<img src=x"),
            "{painted}"
        );
    });
    assert!(fake.asked.lock().expect("asked").is_empty());
}

/// The right edge of everything painted, and of the column, after `text` with every image
/// failed in a column `width` wide.
fn failed_edges(text: &str, width: Width, cx: &mut TestAppContext) -> (Pixels, Pixels) {
    let fake = Arc::new(Fake::default());
    fake.set(URL, ImageLoad::Failed("Too large to show".into()));
    let (_, cx) = open(text, width, Some(fake), cx);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let painted = gpui_kit::base::test_support::texts(window);
        assert!(!painted.is_empty());
        let right = painted
            .iter()
            .map(|text| text.bounds().right())
            .fold(Pixels::ZERO, Pixels::max);
        (right, window.find("text").bounds().right())
    })
}

#[gpui_kit::test]
fn a_long_alt_among_words_wraps_in_its_column(cx: &mut TestAppContext) {
    let (right, column) = failed_edges(
        &format!("See ![the clear button overflowing the panel of the search field at 125%]({URL}) here"),
        Width::RowBrief,
        cx,
    );
    assert!(right <= column, "{right:?} past {column:?}");
}

#[gpui_kit::test]
fn an_image_without_alt_never_shows_its_address_past_the_column(cx: &mut TestAppContext) {
    let long = "https://github.com/user-attachments/assets/70356783-b055-466b-9ba7-3d0d759e6758";
    let (right, column) = failed_edges(&format!("See <img src=\"{long}\"> here"), Width::RowBrief, cx);
    assert!(right <= column, "among words: {right:?} past {column:?}");
}

#[gpui_kit::test]
fn a_block_without_alt_wraps_its_address_in_its_column(cx: &mut TestAppContext) {
    let long = "https://github.com/user-attachments/assets/70356783-b055-466b-9ba7-3d0d759e6758";
    let (right, column) = failed_edges(&format!("<img src=\"{long}\">"), Width::RowBrief, cx);
    assert!(right <= column, "{right:?} past {column:?}");
}

#[gpui_kit::test]
fn a_box_that_is_no_picture_keeps_no_room(cx: &mut TestAppContext) {
    for hints in [
        "width=\"1\" height=\"99999\"",
        "width=\"10\" height=\"9000\"",
        "height=\"3e38\"",
    ] {
        let fake = Arc::new(Fake::default());
        fake.set(URL, ImageLoad::Failed("Too large to show".into()));
        let (_, cx) = open(
            &format!("<img {hints} alt=\"a\" src=\"{URL}\">"),
            Width::Reading,
            Some(fake),
            &mut *cx,
        );
        cx.update(|window, cx| {
            window.render_frame(cx);
            let link = window.find_all_by_role(Role::Link)[0].bounds();
            assert!(link.size.height < gpui_kit::Pixels::from(64.), "{hints}: {link:?}");
        });
    }
}

#[gpui_kit::test]
fn an_image_among_words_shows_once_it_has_come(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    let (view, cx) = open(
        &format!("Before ![a badge]({URL}) after"),
        Width::Reading,
        Some(fake.clone()),
        cx,
    );
    assert_eq!(images(cx), [], "its alt link meanwhile");
    cx.update(|window, _| assert!(painted(window).iter().any(|text| text.contains("a badge"))));
    arrives(&fake, &view, cx);
    let shown: Vec<_> = images(cx)
        .into_iter()
        .map(|(name, bounds)| (name, size(bounds)))
        .collect();
    assert_eq!(shown, [("a badge".to_owned(), (34.5, 23.))]);
}

#[gpui_kit::test]
fn a_reference_image_draws(cx: &mut TestAppContext) {
    let shown = loaded(&format!("![Screenshot][1]\n\n[1]: {URL}"), Width::Reading, cx);
    assert_eq!(shown, [("Screenshot".to_owned(), (192., 128.))]);
}

#[gpui_kit::test]
fn an_image_on_a_lazy_line_of_a_quote_is_a_block(cx: &mut TestAppContext) {
    let shown = loaded(&format!("> The panel:\n![a]({URL})\nSee?"), Width::Reading, cx);
    assert_eq!(shown, [("a".to_owned(), (192., 128.))]);
}

#[gpui_kit::test]
fn images_in_two_pieces_of_text_are_two_tab_stops(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    // The same offset in both pieces, a fold between them.
    let (view, cx) = open(
        &format!("\n\n![a]({URL})\n\n<details open><summary>More</summary>\n\n</details>\n\n![b]({URL})"),
        Width::Reading,
        Some(fake.clone()),
        cx,
    );
    arrives(&fake, &view, cx);
    let ids: Vec<_> = cx.update(|window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::Link)
            .iter()
            .map(|link| link.path().last().cloned())
            .collect()
    });
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
}

/// The same image four times, one of them in a fold, and another between: each says which it is.
#[gpui_kit::test]
fn an_image_opened_says_its_place_in_the_text(cx: &mut TestAppContext) {
    let other = "https://github.com/user-attachments/assets/other";
    let text = format!(
        "![a]({URL}) among words\n\n![b]({URL})\n\n<details open><summary>More</summary>\n\n\
         ![c]({URL}) ![d]({other})\n\n</details>\n\n| x |\n|---|\n| ![e]({URL}) |"
    );
    let listed: Vec<_> = Markdown::images_in(&text, ImagesFrom::Web)
        .into_iter()
        .map(|image| image.alt.expect("an alt").to_string())
        .collect();
    assert_eq!(listed, ["a", "b", "c", "d", "e"]);
    let fake = Arc::new(Fake::default());
    let (view, cx) = open(&text, Width::Reading, Some(fake.clone()), cx);
    let size = shot(cx).size(0);
    fake.set(other, ImageLoad::Ready(size));
    arrives(&fake, &view, cx);
    for name in ["e", "c", "a", "d", "b"] {
        let at = images(cx)
            .into_iter()
            .find_map(|(drawn, bounds)| (drawn == name).then_some(bounds))
            .unwrap_or_else(|| panic!("{name} is drawn"));
        cx.simulate_click(at.center(), gpui_kit::Modifiers::none());
    }
    assert_eq!(*fake.places.lock().expect("places"), [4, 2, 0, 3, 1]);
}

/// A key down and up: a link acts as the key comes up.
fn press(cx: &mut VisualTestContext, key: &'static str) {
    let keystroke = gpui_kit::Keystroke::parse(key).expect("a keystroke");
    cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    cx.run_until_parked();
}
