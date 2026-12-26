//! Images: people's pictures, those of descriptions and comments, their preview.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gargouille_model::{Discussion, Reason, Section, Timestamp};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

use crate::support::{
    Fake, PICTURE, SOURCES, SOURCES_WITH_BOARD, TempDir, child_of, click, comment_saying, details_with_comment, entry,
    focused, image_link, open, open_review_with, open_with_actions, preview_caption, preview_caption_of,
    review_changes, row_id, setup, tab_to, view_entry, view_row, views_fake, wait_for_preview, wait_until,
};

/// Whether the avatar `id` paints initials: their tinted disc inside its circle (a picture is a
/// sprite, not a quad).
fn paints_initials(window: &mut Window, id: gpui_kit::ElementId) -> bool {
    let circle = window.find(id).bounds().scale(window.scale_factor());
    window
        .painted_quads()
        .iter()
        .any(|quad| circle.contains(&quad.bounds.center()) && quad.bounds.size.width < circle.size.width)
}

/// An opened item's head shows its author's picture once it is kept, their initials until
/// then (#521).
#[gpui_kit::test]
fn an_items_head_shows_its_authors_picture_once_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut first = entry(1, Reason::ReviewRequested);
    first.item.author_avatar = Some("https://avatars.example.com/u/1".into());
    *fake.entries.lock().unwrap() = vec![first];
    fake.pictures
        .lock()
        .unwrap()
        .insert("https://avatars.example.com/u/1".into(), PICTURE.to_vec());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| {
        window.try_find(child_of("item-header", "author-avatar")).is_some()
    });
    wait_until(cx, window, |window, _| {
        !paints_initials(window, child_of("item-header", "author-avatar"))
    });
}

/// The images in an item's description and comments (#936): an attachment of the connection
/// draws once read, its alt text until then; one on another host is its alt text, saying so,
/// until it is activated, then draws in place; one that can't be had says so (#942).
#[gpui_kit::test]
fn an_items_description_and_comments_draw_their_images(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(vec![
        Section::Description(
            "It overflows:\n\n![The overflowing button](https://example.com/attachments/shot.png)".into(),
        ),
        Section::Discussion(Discussion {
            comments: vec![gargouille_model::Comment {
                id: "201".into(),
                author: "grace".into(),
                author_is_bot: false,
                body: "Same here:\n\n![Grace's screenshot](https://images.example.com/mine.png)\n\n\
                       ![A missing one](https://example.com/attachments/gone.png)"
                    .into(),
                at: Timestamp(1000),
                avatar: None,
                review: None,
                on_code: false,
            }],
            total: Some(1),
        }),
    ]);
    fake.attachments.lock().unwrap().extend([
        ("https://example.com/attachments/shot.png".into(), PICTURE.to_vec()),
        ("https://example.com/attachments/gone.png".into(), b"a page".to_vec()),
    ]);
    fake.pictures
        .lock()
        .unwrap()
        .insert("https://images.example.com/mine.png".into(), PICTURE.to_vec());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    // An image drawn is its link, named by its alt text, the words no longer painted.
    let drawn = |window: &mut gpui_kit::Window, name: &str| {
        let painted = painted_texts(window);
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|link| link.label() == Some(name))
            && !painted.iter().any(|text| text == name)
    };
    wait_until(cx, window, move |window, _| drawn(window, "The overflowing button"));
    // Another host's: its words, never asked for while unasked.
    for _ in 0..20 {
        cx.run_until_parked();
    }
    let link = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let painted = painted_texts(window);
            assert!(painted.iter().any(|text| text == "Grace's screenshot"), "its alt text");
            assert!(
                painted.iter().any(|text| text == "A missing one"),
                "can't be had: its alt text"
            );
            assert!(
                painted.iter().any(|text| text == "Not an image Gargouille can show"),
                "and that it can't: {painted:?}"
            );
            window
                .find_all_by_role(Role::Link)
                .iter()
                .find(|link| link.label() == Some("Grace's screenshot · On another site: click to load"))
                .and_then(|link| link.path().last().cloned())
                .expect("a link to it")
        })
        .unwrap();
    // Activated: read, and drawn in place.
    click(cx, window, link);
    wait_until(cx, window, move |window, _| drawn(window, "Grace's screenshot"));
}

/// An item whose description shows two images, one of them twice, and whose comments show one
/// each: the older one's on another host. Open, its images drawn.
fn open_item_with_images(cx: &mut TestAppContext, dir: &TempDir, fake: &Arc<Fake>) -> AnyWindowHandle {
    let at = |name: &str| format!("https://example.com/attachments/{name}.png");
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(vec![
        Section::Description(format!(
            "![Before]({0})\n\n![After]({1})\n\n![Before]({0})",
            at("before"),
            at("after")
        )),
        Section::Discussion(Discussion {
            comments: vec![
                comment_saying("201", "![Elsewhere](https://images.example.com/mine.png)", 1000),
                comment_saying("202", &format!("Better:\n\n![Newest]({})", at("newest")), 2000),
            ],
            total: Some(2),
        }),
    ]);
    for name in ["before", "after", "newest"] {
        fake.attachments.lock().unwrap().insert(at(name), PICTURE.to_vec());
    }
    fake.pictures
        .lock()
        .unwrap()
        .insert("https://images.example.com/mine.png".into(), PICTURE.to_vec());
    let window = open(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| {
        !painted_texts(window)
            .iter()
            .any(|text| ["Before", "After", "Newest"].contains(&text.as_str()))
            && window
                .find_all_by_role(Role::Link)
                .iter()
                .any(|link| link.label() == Some("Newest"))
    });
    window
}

/// How many times the images asked for were read, by URL.
fn reads(fake: &Fake) -> HashMap<String, usize> {
    fake.images_read
        .lock()
        .unwrap()
        .iter()
        .fold(HashMap::new(), |mut reads, url| {
            *reads.entry(url.clone()).or_default() += 1;
            reads
        })
}

/// An item's images open together, its description's then its comments' as the page has them
/// (newest first), on the one activated: the second time an image is there is its own place. Each
/// was read once, and nothing on another host by stepping past it (#1000).
#[gpui_kit::test]
fn an_items_images_open_together_on_the_one_activated(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_item_with_images(cx, &dir, &fake);
    let link = |cx: &mut TestAppContext, name: &'static str, nth: usize| {
        cx.update_window(window, |_, window, cx| image_link(window, cx, name, nth))
            .unwrap()
            .unwrap_or_else(|| panic!("{name} is drawn"))
    };
    let press = |cx: &mut TestAppContext, key: &'static str| {
        cx.update_window(window, |_, window, cx| window.press(key, cx)).unwrap();
        cx.run_until_parked();
    };
    let close = |cx: &mut TestAppContext| {
        press(cx, "escape");
        wait_until(cx, window, |window, cx| preview_caption(window, cx).is_none());
    };
    let second = link(cx, "Before", 1);
    click(cx, window, second);
    wait_for_preview(cx, window, "Before, 3 of 5 · 2 × 2 · 74 B");
    press(cx, "right");
    wait_for_preview(cx, window, "Newest, 4 of 5");
    press(cx, "right");
    wait_for_preview(cx, window, "Elsewhere, 5 of 5");
    for _ in 0..10 {
        cx.run_until_parked();
    }
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            painted_texts(window)
                .iter()
                .any(|text| text == "This image is on another site")
        );
    })
    .unwrap();
    assert!(
        !reads(&fake).contains_key("https://images.example.com/mine.png"),
        "seen, not asked for"
    );
    // Only its button reads it.
    click(cx, window, "image-preview-load");
    wait_for_preview(cx, window, "Elsewhere, 5 of 5 · 2 × 2");
    press(cx, "home");
    wait_for_preview(cx, window, "Before, 1 of 5");
    close(cx);
    let newest = link(cx, "Newest", 0);
    click(cx, window, newest);
    wait_for_preview(cx, window, "Newest, 4 of 5");
    assert_eq!(cx.opened_url(), None, "never the browser on its own");
    click(cx, window, "image-preview-browser");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/attachments/newest.png")
    );
    close(cx);
    let reads = reads(&fake);
    assert_eq!(reads.len(), 4, "{reads:?}");
    assert!(reads.values().all(|times| *times == 1), "nothing read twice: {reads:?}");
}

/// The comments that came while the discussion was read wait to be drawn: their images are not
/// among the item's until they are.
#[gpui_kit::test]
fn the_images_of_a_comment_not_drawn_yet_are_not_stepped_to(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    fake.attachments
        .lock()
        .unwrap()
        .insert("https://example.com/attachments/shot.png".into(), PICTURE.to_vec());
    let shot = "![Shot](https://example.com/attachments/shot.png)";
    let mut details = details_with_comment(shot);
    details.insert(0, Section::Description(format!("{shot}\n\nThe description.")));
    details.retain({
        let mut described = false;
        move |section| !matches!(section, Section::Description(_)) || !std::mem::replace(&mut described, true)
    });
    *fake.details.lock().unwrap() = Some(details);
    let read = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    wait_until(cx, window, |window, _| window.try_find("item-discussion-new").is_some());
    wait_until(cx, window, |window, cx| image_link(window, cx, "Shot", 0).is_some());
    let open_first = |cx: &mut TestAppContext| {
        let link = cx
            .update_window(window, |_, window, cx| image_link(window, cx, "Shot", 0))
            .unwrap()
            .expect("the description's");
        click(cx, window, link);
    };
    open_first(cx);
    wait_for_preview(cx, window, "Shot, 2 × 2");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, cx| preview_caption(window, cx).is_none());
    tab_to(cx, window, &"item-discussion-new".into());
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    open_first(cx);
    wait_for_preview(cx, window, "Shot, 1 of 2");
}

/// Closed, the preview leaves the page as it was: the focus on the image it was opened from,
/// nothing scrolled, the same tab.
#[gpui_kit::test]
fn closing_the_preview_leaves_the_page_as_it_was(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_item_with_images(cx, &dir, &fake);
    let link = cx
        .update_window(window, |_, window, cx| image_link(window, cx, "Newest", 0))
        .unwrap()
        .expect("it is drawn");
    tab_to(cx, window, &link);
    let page = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let tabs: Vec<_> = window
                .find_all_by_role(Role::Tab)
                .iter()
                .map(|tab| (tab.label().map(str::to_owned), tab.selected()))
                .collect();
            (window.find(link.clone()).bounds(), tabs)
        })
        .unwrap()
    };
    let before = page(cx);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_for_preview(cx, window, "Newest, 4 of 5");
    assert!(!focused(cx, window, &link));
    cx.update_window(window, |_, window, cx| {
        window.press("left", cx);
        window.press("escape", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, cx| preview_caption(window, cx).is_none());
    assert_eq!(page(cx), before);
    assert!(focused(cx, window, &link), "the focus goes back");
}

/// The preview copies the image itself, and saves the bytes served where the user says; a file
/// that can't be written says why.
#[gpui_kit::test]
fn the_preview_copies_and_saves_the_image_as_served(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_item_with_images(cx, &dir, &fake);
    let link = cx
        .update_window(window, |_, window, cx| image_link(window, cx, "After", 0))
        .unwrap()
        .expect("it is drawn");
    click(cx, window, link);
    wait_until(cx, window, |window, _| window.try_find("image-preview-copy").is_some());
    click(cx, window, "image-preview-copy");
    wait_until(cx, window, |_, cx| {
        cx.read_from_clipboard().is_some_and(|item| {
            item.entries().iter().any(|entry| {
                matches!(entry, gpui_kit::ClipboardEntry::Image(image)
                    if image.format == gpui_kit::ImageFormat::Png && image.bytes == PICTURE)
            })
        })
    });
    let save_to = |cx: &mut TestAppContext, path: PathBuf| {
        click(cx, window, "image-preview-save");
        for _ in 0..500 {
            cx.run_until_parked();
            if cx.did_prompt_for_new_path() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(cx.did_prompt_for_new_path(), "the file chooser opened");
        cx.simulate_new_path_selection(move |_| Some(path));
    };
    let saved = dir.0.join("After.png");
    save_to(cx, saved.clone());
    wait_until(cx, window, |_, _| {
        std::fs::read(&saved).is_ok_and(|bytes| bytes == PICTURE)
    });
    save_to(cx, dir.0.join("no such folder").join("After.png"));
    // Said in the window's corner.
    wait_until(cx, window, |window, cx| {
        use gpui_kit::component::WindowExt as _;
        window.notifications(cx).len() == 1
    });
    assert!(preview_caption_of(cx, window).is_some(), "still open");
}

/// Large screenshots in a description's table, as pull request 997 had them, all draw, each
/// decoded at the size it draws at: they weigh far less than at their own.
#[gpui_kit::test]
fn a_table_of_large_screenshots_draws_them_all(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let mut shot = std::io::Cursor::new(Vec::new());
    image::GrayImage::new(1280, 704)
        .write_to(&mut shot, image::ImageFormat::Png)
        .unwrap();
    let url = |at: usize| format!("https://example.com/attachments/shot-{at}.png");
    let rows = (0..4)
        .map(|row| format!("| {row} | ![]({}) | ![]({}) |", url(row * 2), url(row * 2 + 1)))
        .collect::<Vec<_>>()
        .join("\n");
    *fake.details.lock().unwrap() = Some(vec![Section::Description(format!(
        "| | Light | Dark |\n|---|---|---|\n{rows}"
    ))]);
    for at in 0..8 {
        fake.attachments.lock().unwrap().insert(url(at), shot.get_ref().clone());
    }
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |_, cx| {
        let images = &cx.global::<gargouille::parts::images::Images>().0;
        images.decoded().0 == 8
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let painted = painted_texts(window).join(" ");
        assert!(
            !painted.contains("Too large") && !painted.contains("https://"),
            "{painted}"
        );
        // Each a line tall in its cell: all eight weigh less than one at its own size (3.6 MB).
        let weight = cx.global::<gargouille::parts::images::Images>().0.decoded().1;
        assert!(weight < 1024 * 1024, "{weight}");
    })
    .unwrap();
}

/// The texts painted in `window`.
fn painted_texts(window: &gpui_kit::Window) -> Vec<String> {
    gpui_kit::base::test_support::texts(window)
        .iter()
        .map(|text| text.text().to_owned())
        .collect()
}

/// An item's row in the inbox and in a view shows its author's picture once kept, read after
/// its feed was read without the item being opened (#521, #600).
#[gpui_kit::test]
fn an_items_rows_show_its_authors_picture_once_kept(cx: &mut TestAppContext) {
    let fake = views_fake();
    let mut entries = fake.entries.lock().unwrap().clone();
    entries[0].item.author_avatar = Some("https://avatars.example.com/u/1".into());
    *fake.entries.lock().unwrap() = entries;
    fake.pictures
        .lock()
        .unwrap()
        .insert("https://avatars.example.com/u/1".into(), PICTURE.to_vec());
    let dir = TempDir::new();
    let window = open(cx, setup(&dir, &fake, SOURCES_WITH_BOARD));
    let avatar = || gpui_kit::ElementId::from((row_id(1), "author"));
    wait_until(cx, window, |window, _| window.try_find(avatar()).is_some());
    // Nothing opened: the sync read it.
    wait_until(cx, window, |window, _| !paints_initials(window, avatar()));

    click(cx, window, "place-views");
    click(cx, window, view_entry("review_requests"));
    let in_view = || gpui_kit::ElementId::from((view_row(1), "author"));
    wait_until(cx, window, |window, _| window.try_find(in_view()).is_some());
    wait_until(cx, window, |window, _| !paints_initials(window, in_view()));
}

/// A review thread's comments show their authors' pictures once kept (#521).
#[gpui_kit::test]
fn a_review_threads_comments_show_their_authors_pictures_once_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_review_with(cx, &dir, &fake, |_, fake| {
        let mut changes = review_changes();
        changes.threads[0].comments[0].avatar = Some("https://avatars.example.com/u/2".into());
        *fake.changes.lock().unwrap() = Some(changes);
        fake.pictures
            .lock()
            .unwrap()
            .insert("https://avatars.example.com/u/2".into(), PICTURE.to_vec());
    });
    let avatar = child_of("review-thread-t1-0-comment", "avatar");
    wait_until(cx, window, |window, _| window.try_find(avatar.clone()).is_some());
    wait_until(cx, window, |window, _| !paints_initials(window, avatar.clone()));
}
