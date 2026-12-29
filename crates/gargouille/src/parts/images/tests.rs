//! Decoding within bounds at the size drawn, and keeping pixels without ever failing for room.

use std::sync::Arc;

use gargouille_engine::{ImageFormat, ImageProblem};
use gargouille_ui::ImageLoad;
use gpui_kit::{EntityId, RenderImage};

use super::{DECODED_ANIMATION, DECODED_BYTES, MAX_FRAMES, Outcome, Read, Slots, decode, level, measure, weight};

/// A GIF on a `width`×`height` canvas, of `frames` frames of one pixel each: a few bytes each,
/// a whole canvas each decoded.
fn gif(width: u16, height: u16, frames: usize) -> Vec<u8> {
    let mut bytes = b"GIF89a".to_vec();
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    // A global table of two colours, black and white.
    bytes.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff]);
    for _ in 0..frames {
        // Shown a tenth of a second, then a 1×1 image at the corner.
        bytes.extend_from_slice(&[0x21, 0xf9, 0x04, 0x00, 0x0a, 0x00, 0x00, 0x00]);
        bytes.extend_from_slice(&[0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
        bytes.extend_from_slice(&[0x02, 0x02, 0x44, 0x01, 0x00]);
    }
    bytes.push(0x3b);
    bytes
}

/// The CRC-32 of a PNG chunk's type and data.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A PNG's signature, header saying `width`×`height` and the start of its pixels, none there:
/// what a decoder reads before it allocates.
fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut chunk = b"IHDR".to_vec();
    chunk.extend_from_slice(&width.to_be_bytes());
    chunk.extend_from_slice(&height.to_be_bytes());
    chunk.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&13_u32.to_be_bytes());
    bytes.extend_from_slice(&chunk);
    bytes.extend_from_slice(&crc32(&chunk).to_be_bytes());
    bytes.extend_from_slice(&1_u32.to_be_bytes());
    bytes.extend_from_slice(b"IDAT");
    bytes
}

#[test]
fn an_animation_is_decoded_within_its_budget_every_frame_counted() {
    // 1024×1024: 4 MB a frame decoded.
    let within = DECODED_ANIMATION / (1024 * 1024 * 4);
    let frames = decode(ImageFormat::Gif, &gif(1024, 1024, within), 1024).expect("within the budget");
    assert_eq!(frames.len(), within);
    assert_eq!(
        decode(ImageFormat::Gif, &gif(1024, 1024, within + 1), 1024).err(),
        Some(ImageProblem::TooLarge),
        "one frame more goes past it: refused"
    );
    assert!(
        decode(ImageFormat::Gif, &gif(1, 1, MAX_FRAMES + 1), 1).is_err(),
        "too many frames"
    );
    let small = decode(ImageFormat::Gif, &gif(64, 32, 3), 16).expect("decodes");
    assert_eq!(small.len(), 3);
    assert!(small.iter().all(|frame| frame.buffer().dimensions() == (16, 8)));
    assert_eq!(
        std::time::Duration::from(small[0].delay()).as_millis(),
        100,
        "its pace kept"
    );
}

#[test]
fn an_image_too_large_is_refused_by_its_header_and_says_so() {
    let png = |width, height| measure(ImageFormat::Png, &png_header(width, height));
    // 9000×9000: 324 MB decoded.
    assert_eq!(png(9000, 9000), Err(ImageProblem::TooLarge));
    assert_eq!(png(20_000, 10), Err(ImageProblem::TooLarge));
    assert_eq!(
        measure(ImageFormat::Gif, &gif(20_000, 20_000, 1)),
        Err(ImageProblem::TooLarge)
    );
    assert_eq!(png(7680, 4320), Ok((7680, 4320)), "an 8K screenshot");
    assert_eq!(
        measure(ImageFormat::Png, b"\x89PNG\r\n\x1a\n"),
        Err(ImageProblem::NotDrawn)
    );
}

/// A PNG of `width`×`height` black pixels.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("a PNG");
    bytes.into_inner()
}

#[test]
fn an_image_is_decoded_at_the_size_it_draws_at() {
    let decoded = |width| {
        let frames = decode(ImageFormat::Png, &png(640, 352), width).expect("decodes");
        frames[0].buffer().dimensions()
    };
    assert_eq!(decoded(80), (80, 44));
    assert_eq!(decoded(640), (640, 352));
    assert_eq!(decoded(2000), (640, 352), "never larger than it is");
}

#[test]
fn what_is_transparent_lends_no_colour_to_an_edge() {
    // White beside transparent black.
    let mut pixels = image::RgbaImage::new(4, 1);
    for x in 1..4 {
        pixels.put_pixel(x, 0, image::Rgba([255, 255, 255, 255]));
    }
    let small = super::shrunk(pixels, 2);
    assert!(small.get_pixel(0, 0)[3] < 255);
    assert!(small.pixels().all(|pixel| pixel[0] >= 250), "{small:?}");
}

#[test]
fn a_level_covers_what_is_drawn_and_no_more_than_twice() {
    assert_eq!(level(5120, 58), 80);
    assert_eq!(level(5120, 1520), 2560);
    assert_eq!(level(5120, 5120), 5120);
    assert_eq!(level(100, 400), 100, "its own at most");
    assert_eq!(level(1, 0), 1);
    for drawn in 1..3000 {
        let level = level(3000, drawn);
        assert!(level >= drawn && level < drawn * 2 + 2, "{drawn}: {level}");
    }
}

/// A decoded image of `width`×`height` pixels.
fn image(width: u32, height: u32) -> Arc<RenderImage> {
    let pixels = image::RgbaImage::new(width, height);
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
}

fn view(id: u64) -> EntityId {
    EntityId::from(id)
}

/// What reading an image of `size` says, weighing 1 KB.
fn a_read(size: (u32, u32)) -> Read {
    Read { size, bytes: 1024 }
}

/// `slots` with `urls` read, each of `size`, `bound` bytes of pixels kept.
fn read(urls: &[&str], size: (u32, u32), bound: usize) -> Slots {
    let mut slots = Slots {
        bound,
        ..Slots::default()
    };
    for url in urls {
        assert!(matches!(slots.now(url, view(1)), (ImageLoad::Loading(_), true)));
        assert!(!slots.now(url, view(1)).1, "read once");
        assert_eq!(slots.settle(url, &Outcome::Got(a_read(size))).views, [view(1)]);
    }
    slots
}

#[test]
fn a_tables_large_screenshots_all_show_together() {
    // As #997 has them: eight of 5120×2816, 58 MB each at their own size, here each as wide as a
    // reading column at 200 %.
    let urls = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let mut slots = read(&urls, (5120, 2816), DECODED_BYTES);
    for url in urls {
        let (_, decode) = slots.pixels(url, 1520, view(1));
        let width = decode.expect("to decode");
        slots.settle_pixels(url, Outcome::Got(image(width, width * 2816 / 5120)));
    }
    for url in urls {
        let (pixels, decode) = slots.pixels(url, 1520, view(1));
        assert!(pixels.is_some() && decode.is_none(), "{url}");
    }
    assert!(slots.weight <= DECODED_BYTES);
}

#[test]
fn past_the_room_what_is_on_screen_stays_and_what_is_not_goes_then_comes_back() {
    // Room for two images of 10×10.
    let mut slots = read(&["a", "b", "c", "d"], (10, 10), 2 * 10 * 10 * 4);
    for url in ["a", "b"] {
        assert_eq!(slots.pixels(url, 10, view(1)).1, Some(10));
        slots.settle_pixels(url, Outcome::Got(image(10, 10)));
    }
    // A frame draws both, and a third: all three are on screen, none fails.
    for url in ["a", "b", "c"] {
        let _ = slots.pixels(url, 10, view(1));
    }
    let settled = slots.settle_pixels("c", Outcome::Got(image(10, 10)));
    assert!(settled.dropped.is_empty(), "none on screen is let go");
    // Scrolled: only `c` and `d` are drawn since.
    for url in ["c", "d"] {
        let _ = slots.pixels(url, 10, view(2));
    }
    let settled = slots.settle_pixels("d", Outcome::Got(image(10, 10)));
    assert_eq!(settled.dropped.len(), 2, "`a` and `b` go");
    assert_eq!(
        settled.views,
        [view(2), view(1)],
        "their view draws again, if it shows them"
    );
    assert_eq!(slots.weight, 2 * 10 * 10 * 4);
    // Scrolled back: laid out as before, decoded again.
    assert!(matches!(slots.now("a", view(1)), (ImageLoad::Ready(_), false)));
    let (pixels, decode) = slots.pixels("a", 10, view(1));
    assert!(pixels.is_none() && decode == Some(10));
}

#[test]
fn several_that_come_between_two_frames_let_none_on_screen_go() {
    // Room for one image of 10×10; four are on screen.
    let urls = ["a", "b", "c", "d"];
    let mut slots = read(&urls, (10, 10), 10 * 10 * 4);
    let frame = |slots: &mut Slots| -> Vec<&str> {
        let decode = |url: &&str| slots.pixels(url, 10, view(1)).1.is_some();
        urls.into_iter().filter(decode).collect()
    };
    assert_eq!(frame(&mut slots), urls);
    // Two come, a frame, then the two others, none drawn in between.
    for burst in [["a", "b"], ["c", "d"]] {
        for url in burst {
            let settled = slots.settle_pixels(url, Outcome::Got(image(10, 10)));
            assert!(settled.dropped.is_empty(), "{url} lets one on screen go");
        }
        assert!(frame(&mut slots).is_empty(), "none decoded again");
    }
    assert_eq!(slots.weight, 4 * 10 * 10 * 4);
}

#[test]
fn a_view_showing_a_smaller_one_draws_the_larger_that_replaces_it() {
    let mut slots = read(&["a"], (1000, 500), DECODED_BYTES);
    let _ = slots.pixels("a", 100, view(1));
    slots.settle_pixels("a", Outcome::Got(image(125, 63)));
    let _ = slots.pixels("a", 100, view(1));
    // Another view asks for more: both draw what comes.
    let (_, decode) = slots.pixels("a", 900, view(2));
    assert_eq!(decode, Some(1000));
    // The first draws once more meanwhile.
    let _ = slots.pixels("a", 100, view(1));
    let settled = slots.settle_pixels("a", Outcome::Got(image(1000, 500)));
    assert_eq!(settled.views, [view(2), view(1)]);
}

#[test]
fn drawn_larger_it_is_decoded_again_its_pixels_there_meanwhile() {
    let mut slots = read(&["a"], (1000, 500), DECODED_BYTES);
    assert_eq!(slots.pixels("a", 100, view(1)).1, Some(125));
    // Another view while it is decoded: it waits too, nothing more is decoded.
    assert_eq!(slots.pixels("a", 900, view(2)).1, None);
    let settled = slots.settle_pixels("a", Outcome::Got(image(125, 63)));
    assert_eq!(settled.views, [view(1), view(2)]);
    let (pixels, decode) = slots.pixels("a", 900, view(2));
    assert!(pixels.is_some());
    assert_eq!(decode, Some(1000));
    let settled = slots.settle_pixels("a", Outcome::Got(image(1000, 500)));
    assert_eq!(settled.dropped.len(), 1, "the smaller one goes");
    let (pixels, decode) = slots.pixels("a", 100, view(1));
    assert_eq!(pixels.map(|pixels| weight(&pixels)), Some(1000 * 500 * 4));
    assert_eq!(decode, None, "enough for the smaller");
    assert_eq!(slots.weight, 1000 * 500 * 4);
}

#[test]
fn a_file_now_smaller_than_it_was_is_decoded_once() {
    let mut slots = read(&["a"], (1200, 800), DECODED_BYTES);
    assert_eq!(slots.pixels("a", 1200, view(1)).1, Some(1200));
    // Written again meanwhile: what was decoded is all there is.
    slots.reread("a", a_read((100, 200)));
    slots.settle_pixels("a", Outcome::Got(image(100, 200)));
    let (kept, decode) = slots.pixels("a", 1200, view(1));
    assert!(kept.is_some());
    assert_eq!(decode, None, "never again for pixels it does not have");
    let (ImageLoad::Ready(size), _) = slots.now("a", view(1)) else {
        panic!("it is here");
    };
    assert_eq!((i32::from(size.width), i32::from(size.height)), (100, 200));
}

#[test]
fn one_that_fails_says_why_and_is_not_read_again() {
    for problem in [
        ImageProblem::TooLarge,
        ImageProblem::NotDrawn,
        ImageProblem::Unavailable,
    ] {
        let mut slots = Slots::default();
        let _ = slots.now("a", view(1));
        slots.settle("a", &Outcome::Failed(problem));
        assert_eq!(slots.now("a", view(1)), (ImageLoad::Failed(super::why(problem)), false));
    }
}

#[test]
fn an_image_waiting_to_be_asked_says_so_and_is_not_read_again() {
    let mut slots = Slots::default();
    let _ = slots.now("other", view(1));
    slots.settle("other", &Outcome::AskFirst);
    assert!(matches!(slots.now("other", view(1)), (ImageLoad::Waiting(_), false)));
}

/// The connections changed: another may have what none could give; what is here is not read again.
#[test]
fn what_could_not_be_had_is_read_again_once_the_connections_changed() {
    let mut slots = read(&["here"], (10, 10), DECODED_BYTES);
    assert!(!slots.connections_changed(), "nothing to draw again");
    for (url, read) in [
        ("failed", Outcome::Failed(ImageProblem::Unavailable)),
        ("other", Outcome::AskFirst),
    ] {
        let _ = slots.now(url, view(1));
        slots.settle(url, &read);
    }
    let _ = slots.now("reading", view(1));

    assert!(slots.connections_changed());

    assert!(
        slots.now("failed", view(1)).1 && slots.now("other", view(1)).1,
        "read again"
    );
    assert!(!slots.now("reading", view(1)).1, "still being read");
    assert!(matches!(slots.now("here", view(1)), (ImageLoad::Ready(_), false)));
}

/// A connection comes while an image is read without it: what that read says does not count, and who
/// waited draws again, which reads it.
#[test]
fn an_image_read_while_the_connections_changed_is_read_again() {
    for read in [Outcome::Failed(ImageProblem::Unavailable), Outcome::AskFirst] {
        let mut slots = Slots::default();
        let _ = slots.now("a", view(1));
        slots.connections_changed();
        assert_eq!(slots.settle("a", &read).views, [view(1)]);
        assert!(slots.now("a", view(1)).1, "read again");
        slots.settle("a", &read);
        assert!(!slots.now("a", view(1)).1, "of the connections there are");
    }

    // The same as its bytes are read again to be decoded.
    let mut slots = self::read(&["a"], (10, 10), DECODED_BYTES);
    let _ = slots.pixels("a", 10, view(1));
    slots.connections_changed();
    let settled = slots.settle_pixels("a", Outcome::Failed(ImageProblem::Unavailable));
    assert_eq!(settled.views, [view(1)]);
    assert!(slots.now("a", view(1)).1);
}

#[test]
fn one_the_user_asked_for_stays_asked_for() {
    let window = gpui_kit::WindowHandle::<gpui_kit::Empty>::new(1.into()).into();
    let mut slots = Slots::default();
    let _ = slots.now("other", view(1));
    assert!(!slots.ask("other", window), "not while it is read");
    slots.settle("other", &Outcome::AskFirst);
    assert!(!slots.asked.contains("other"), "waiting is not asking");
    assert!(slots.ask("other", window));
    // Read, then failed, then read again: the engine is told each time that the user asked.
    for read in [
        Outcome::Got(a_read((10, 10))),
        Outcome::Failed(ImageProblem::Unavailable),
    ] {
        slots.settle("other", &read);
        assert!(slots.asked.contains("other"));
    }
}

#[test]
fn an_image_forgotten_is_read_again_and_its_pixels_let_go() {
    let mut slots = read(&["file:/a.png"], (10, 10), DECODED_BYTES);
    assert_eq!(slots.bytes("file:/a.png"), Some(1024));
    let _ = slots.pixels("file:/a.png", 10, view(1));
    slots.settle_pixels("file:/a.png", Outcome::Got(image(10, 10)));
    let forgotten = slots.forget("file:/a.png");
    assert_eq!((forgotten.dropped.len(), slots.weight), (1, 0));
    assert_eq!(forgotten.views, [view(1)], "what shows it draws again");
    assert_eq!(slots.bytes("file:/a.png"), None);
    assert!(slots.now("file:/a.png", view(1)).1, "read again");
}

#[test]
fn a_file_an_agent_shows_is_read_from_its_folders_only() {
    let root = std::env::temp_dir().join(format!("gargouille-shown-{}", std::process::id()));
    let (work, other) = (root.join("work"), root.join("other"));
    std::fs::create_dir_all(work.join("shots")).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let (mine, theirs, notes) = (work.join("shots/a.png"), other.join("b.png"), work.join("notes.md"));
    std::fs::write(&mine, png(2, 2)).unwrap();
    std::fs::write(&theirs, png(2, 2)).unwrap();
    std::fs::write(&notes, "# Notes").unwrap();
    let folders = [root.join("gone"), work.clone()];
    let problem = |path: &std::path::Path| super::shown(path, &folders).err();
    assert_eq!(problem(&mine), None);
    assert_eq!(problem(&theirs), Some(ImageProblem::Unavailable));
    assert_eq!(problem(&work.join("../other/b.png")), Some(ImageProblem::Unavailable));
    assert_eq!(problem(&work.join("none.png")), Some(ImageProblem::Unavailable));
    assert_eq!(problem(&notes), Some(ImageProblem::NotDrawn));
    assert_eq!(problem(&work), Some(ImageProblem::NotDrawn), "a folder");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&theirs, work.join("link.png")).unwrap();
        assert_eq!(problem(&work.join("link.png")), Some(ImageProblem::Unavailable));
    }
    let _ = std::fs::remove_dir_all(&root);
}
