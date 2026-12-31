//! Attachments in the composer (#526).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gargouille::Workspace;
use gargouille_model::Reason;
use gargouille_model::agent::SessionKey;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

use super::entry_seq;
use crate::support::{
    Fake, PICTURE, SOURCES, TempDir, child_of, click, draft_with_chosen, entry, focused, key, open_draft,
    open_workspace, painted, preview_caption, prompts_received, row_id, send, send_draft, session_model, setup,
    start_again, start_in_folder, wait_for_preview, wait_until, write_agents,
};
#[cfg(unix)]
use crate::support::{slow_agent, write_named_agents};

/// A PNG the kit's stories show.
fn screenshot_png() -> gpui_kit::Image {
    gpui_kit::Image::from_bytes(
        gpui_kit::ImageFormat::Png,
        include_bytes!("../../../../ui/assets/samples/screenshot.png").to_vec(),
    )
}

/// A session of the fake agent run with `args` (`--prompts-to` added), started from the Agents
/// place, its tab open: the window, the workspace, the session and where its prompts are written.
fn session_of(
    cx: &mut TestAppContext,
    dir: &TempDir,
    args: &[&str],
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>, SessionKey, PathBuf) {
    let fake = Arc::new(Fake::default());
    let recorded = dir.0.join("prompts.jsonl");
    let recording = recorded.display().to_string();
    let mut args: Vec<&str> = args.to_vec();
    args.extend(["--prompts-to", &recording]);
    write_agents(dir, &args);
    let (window, workspace) = open_workspace(cx, setup(dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    // What the agent takes is known: the chips can say how each goes.
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.session_panel(key).unwrap().read(cx).prompt_support().is_some()
    });
    (window, workspace, key, recorded)
}

/// The open session's composer's field.
fn composer_input(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
    key: SessionKey,
) -> gpui_kit::Entity<gpui_kit::component::input::TextareaState> {
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell
            .session_panel(key)
            .unwrap()
            .read(cx)
            .composer()
            .read(cx)
            .input()
            .clone()
    })
}

/// What the open session's composer's field holds.
fn composer_text(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>, key: SessionKey) -> String {
    let input = composer_input(cx, workspace, key);
    cx.update(|cx| input.read(cx).value().to_string())
}

/// Pastes `item` in the open session's composer.
fn paste_in_composer(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    key: SessionKey,
    item: gpui_kit::ClipboardItem,
) {
    let input = composer_input(cx, workspace, key);
    cx.write_to_clipboard(item);
    cx.update_window(window, |_, window, cx| {
        let focus = gpui_kit::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&focus, cx);
        window.dispatch_action(Box::new(gpui_kit::component::input::Paste), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Drops `paths` on the open session's composer.
fn drop_on_composer(cx: &mut TestAppContext, window: AnyWindowHandle, paths: &[PathBuf]) {
    drop_on(cx, window, "session-composer", paths);
}

/// Drops `paths` on composer `composer`.
fn drop_on(cx: &mut TestAppContext, window: AnyWindowHandle, composer: &'static str, paths: &[PathBuf]) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let position = window.find(composer).bounds().center();
        let paths = gpui_kit::ExternalPaths(paths.to_vec().into());
        window.dispatch_event(
            gpui_kit::PlatformInput::FileDrop(gpui_kit::FileDropEvent::Entered { position, paths }),
            cx,
        );
        window.render_frame(cx);
        window.dispatch_event(
            gpui_kit::PlatformInput::FileDrop(gpui_kit::FileDropEvent::Submit { position }),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
}

/// The composer's attachment chips, in order: their names.
fn chips_in(window: &mut Window) -> Vec<String> {
    chips_within(window, "session-composer")
}

/// The attachment chips of composer `composer`, in order: their names.
fn chips_within(window: &mut Window, composer: &'static str) -> Vec<String> {
    if window.try_find(composer).is_none() {
        return Vec::new();
    }
    window
        .within(composer)
        .find_all_by_role(Role::Group)
        .into_iter()
        .filter(|chip| {
            chip.path().last().is_some_and(
                |id| matches!(id, gpui_kit::ElementId::Name(name) if name.starts_with("session-attachment-")),
            )
        })
        .filter_map(|chip| chip.label().map(str::to_owned))
        .collect()
}

/// [`chips_in`] the window, drawn again.
fn composer_chips(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        chips_in(window)
    })
    .unwrap()
}

#[gpui_kit::test]
fn a_pasted_image_goes_as_an_image_block_and_shows_in_the_transcript_after_a_restart(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, recorded) = session_of(cx, &dir, &["--image"]);

    paste_in_composer(
        cx,
        window,
        &workspace,
        key,
        gpui_kit::ClipboardItem::new_image(&screenshot_png()),
    );
    assert_eq!(composer_chips(cx, window), ["Pasted image"]);
    assert_eq!(composer_text(cx, &workspace, key), "", "nothing written");
    wait_until(cx, window, |window, _| painted(window).contains("as an image"));

    send(cx, window, &workspace, key, "content");
    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());
    let prompt = prompts_received(&recorded).remove(0);
    assert!(prompt.contains(r#""type":"image""#), "{prompt}");
    assert!(prompt.contains(r#""mimeType":"image/png""#), "{prompt}");
    assert_eq!(composer_chips(cx, window), Vec::<String>::new(), "sent: the chips went");
    // In the transcript: the message's attachment (its second block, after the text), the image
    // read back to show it.
    let chip = sent_chip(cx, &workspace, key, 1);
    wait_until(cx, window, |window, _| {
        window
            .try_find(chip.clone())
            .is_some_and(|chip| chip.label() == Some("Pasted image"))
    });
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.session_panel(key).unwrap().read(cx).images_shown() == 1
    });

    // Gargouille started again: the message still shows what it sent.
    let (window, workspace) = start_again(cx, window, workspace, setup(&dir, &Arc::new(Fake::default()), SOURCES));
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(key, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.session_panel(key).is_some()
    });
    let chip = sent_chip(cx, &workspace, key, 1);
    wait_until(cx, window, |window, _| {
        window
            .try_find(chip.clone())
            .is_some_and(|chip| chip.label() == Some("Pasted image"))
    });
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.session_panel(key).unwrap().read(cx).images_shown() == 1
    });
}

/// What a composer has attached opens large from its thumbnail, its images stepped through, a
/// file that is none left out; sent, the message's images open together, those its text shows
/// first. None has a page to open in the browser (#1000).
#[gpui_kit::test]
fn attached_images_open_together_before_and_after_they_are_sent(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, _) = session_of(cx, &dir, &["--image"]);
    let (shot, notes) = (dir.0.join("shot.png"), dir.0.join("notes.md"));
    std::fs::write(&shot, PICTURE).unwrap();
    std::fs::write(&notes, "# Bug").unwrap();
    drop_on_composer(cx, window, &[notes, shot]);
    paste_in_composer(
        cx,
        window,
        &workspace,
        key,
        gpui_kit::ClipboardItem::new_image(&screenshot_png()),
    );
    let thumbnail = |cx: &mut TestAppContext, label: &'static str| {
        let mut found = None;
        wait_until(cx, window, |window, cx| {
            window.render_frame(cx);
            found = window
                .find_all_by_role(Role::Button)
                .iter()
                .find(|button| button.label() == Some(label))
                .and_then(|button| button.path().last().cloned());
            found.is_some()
        });
        found.expect("its thumbnail")
    };
    let pasted = thumbnail(cx, "Preview Pasted image");
    click(cx, window, pasted);
    wait_for_preview(cx, window, "Pasted image, 2 of 2 · 192 × 128");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("image-preview-browser").is_none(), "no address");
        assert!(window.try_find("image-preview-save").is_some());
        window.press("left", cx);
    })
    .unwrap();
    wait_for_preview(cx, window, "shot.png, 1 of 2 · 2 × 2");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, cx| preview_caption(window, cx).is_none());
    let composer: gpui_kit::ElementId = "session-composer".into();
    assert!(focused(cx, window, &composer), "back in the field");

    send(
        cx,
        window,
        &workspace,
        key,
        "See ![Theirs](https://images.example.com/a.png)",
    );
    wait_until(cx, window, |window, _| chips_in(window).is_empty());
    let sent = thumbnail(cx, "Preview Pasted image");
    click(cx, window, sent);
    wait_for_preview(cx, window, "Pasted image, 3 of 3 · 192 × 128");
    cx.update_window(window, |_, window, cx| window.press("home", cx))
        .unwrap();
    wait_for_preview(cx, window, "Theirs, 1 of 3");
}

#[gpui_kit::test]
fn the_images_an_agent_read_are_counted_beside_its_steps_and_open(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, _) = session_of(cx, &dir, &[]);
    let file = |name: &str| dir.0.join(name);
    let (shot, other, gone, notes) = (file("shot.png"), file("other.png"), file("gone.png"), file("notes.md"));
    std::fs::write(&shot, PICTURE).unwrap();
    std::fs::write(&other, PICTURE).unwrap();
    std::fs::write(&notes, "# Bug").unwrap();
    // The drawn buttons whose name starts with `start`.
    let buttons = |window: &Window, start: &str| -> Vec<(String, gpui_kit::ElementId)> {
        window
            .find_all_by_role(Role::Button)
            .iter()
            .filter_map(|button| Some((button.label()?.to_owned(), button.path().last()?.clone())))
            .filter(|(label, _)| label.starts_with(start))
            .collect()
    };
    let wait_for = |cx: &mut TestAppContext, start: &'static str, count: usize| {
        let mut found = Vec::new();
        wait_until(cx, window, |window, cx| {
            window.render_frame(cx);
            found = buttons(window, start);
            found.len() == count
        });
        found
    };
    let read = |cx: &mut TestAppContext, paths: &[&PathBuf]| {
        let paths: Vec<String> = paths.iter().map(|path| path.display().to_string()).collect();
        send(cx, window, &workspace, key, &format!("read-file {}", paths.join(" ")));
    };

    read(cx, &[&gone, &notes]);
    wait_for(cx, "1 step", 1);
    // One named twice, as a call reading two parts of a file does: shown once.
    read(cx, &[&notes, &shot, &gone, &other, &shot]);
    wait_for(cx, "1 step", 2);
    // Folded: how many, beside the steps that hold some. A file gone or that is no image counts
    // for none.
    let count = wait_for(cx, "Preview", 1).remove(0);
    assert_eq!(count.0, "Preview 2 images");
    click(cx, window, count.1);
    wait_for_preview(cx, window, "shot.png, 1 of 2 · 2 × 2");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, cx| preview_caption(window, cx).is_none());

    // Unfolded: each at the end of its step's line, opened on it.
    let steps = wait_for(cx, "1 step", 2).remove(1);
    click(cx, window, steps.1);
    let shown = wait_for(cx, "Preview", 3);
    let names: Vec<&str> = shown.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["Preview 2 images", "Preview shot.png", "Preview other.png"]);
    click(cx, window, shown[2].1.clone());
    wait_for_preview(cx, window, "other.png, 2 of 2 · 2 × 2");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, cx| preview_caption(window, cx).is_none());

    // Changed, then read again: it shows as it is now.
    std::fs::write(&shot, screenshot_png().bytes()).unwrap();
    read(cx, &[&shot]);
    let again = wait_for(cx, "Preview 1 image", 1).remove(0);
    click(cx, window, again.1);
    wait_for_preview(cx, window, "shot.png, 192 × 128");
}

#[gpui_kit::test]
fn a_file_an_agents_message_shows_draws_and_opens(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, _) = session_of(cx, &dir, &[]);
    let shot = dir.0.join("shown.png");
    std::fs::write(&shot, PICTURE).unwrap();
    let said = format!("/say ![Shot]({})", gargouille_model::agent::file_uri(&shot).unwrap());
    // The links called `Shot`: the agent's messages' only, never the user's own words.
    let shots = |cx: &mut TestAppContext, count: usize| {
        let mut found = Vec::new();
        wait_until(cx, window, |window, cx| {
            window.render_frame(cx);
            found = window
                .find_all_by_role(Role::Link)
                .iter()
                .filter(|link| link.label() == Some("Shot"))
                .filter_map(|link| link.path().last().cloned())
                .collect();
            found.len() == count
        });
        found
    };
    send(cx, window, &workspace, key, &said);
    let first = shots(cx, 1).remove(0);
    click(cx, window, first);
    wait_for_preview(cx, window, "Shot, 2 × 2");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, cx| preview_caption(window, cx).is_none());

    // Written again by no tool call, then shown again: as it is now.
    std::fs::write(&shot, screenshot_png().bytes()).unwrap();
    send(cx, window, &workspace, key, &said);
    let again = shots(cx, 2).remove(1);
    let wide = |cx: &mut TestAppContext, image: gpui_kit::ElementId| {
        wait_until(cx, window, |window, cx| {
            window.render_frame(cx);
            window
                .try_find(image.clone())
                .is_some_and(|image| f32::from(image.bounds().size.width) > 100.)
        });
    };
    wide(cx, again);

    // Shown before it is there, then once it is: the failure is not kept for the second.
    let late = dir.0.join("late shot.png");
    let said = format!(
        "/say ![Shot](<file:///{}>)",
        late.display().to_string().trim_start_matches('/')
    );
    send(cx, window, &workspace, key, &said);
    wait_until(cx, window, |window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::Link)
            .iter()
            .any(|link| link.label() == Some("Shot · Couldn't load"))
    });
    std::fs::write(&late, screenshot_png().bytes()).unwrap();
    send(cx, window, &workspace, key, &said);
    let there = shots(cx, 3).remove(2);
    wide(cx, there);
}

#[gpui_kit::test]
fn a_file_dropped_or_picked_goes_as_a_link_to_an_agent_without_embedded_context(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, recorded) = session_of(cx, &dir, &[]);
    let notes = dir.0.join("notes.md");
    std::fs::write(&notes, "# Bug\n\nIt crashes.").unwrap();
    let log = dir.0.join("build.log");
    std::fs::write(&log, "error: it failed").unwrap();

    drop_on_composer(cx, window, std::slice::from_ref(&notes));
    // The attach button asks the system's file chooser.
    click(cx, window, "session-attach");
    assert!(cx.did_prompt_for_paths(), "the file chooser opened");
    let picked = log.clone();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.files && options.multiple, "{options:?}");
        Some(vec![picked])
    });
    cx.run_until_parked();
    wait_until(cx, window, |window, _| chips_in(window).len() == 2);
    assert_eq!(composer_chips(cx, window), ["notes.md", "build.log"]);
    wait_until(cx, window, |window, _| {
        let text = painted(window);
        text.contains("MD · 18 B · as a link") && text.contains("LOG · 16 B · as a link")
    });

    send(cx, window, &workspace, key, "look");
    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());
    let prompt = prompts_received(&recorded).remove(0);
    assert_eq!(prompt.matches(r#""type":"resource_link""#).count(), 2, "{prompt}");
    assert!(prompt.contains(r#""name":"notes.md""#), "{prompt}");
    assert!(prompt.contains(r#""name":"build.log""#), "{prompt}");
    assert!(!prompt.contains("It crashes"), "not embedded: {prompt}");
    let (notes_chip, log_chip) = (sent_chip(cx, &workspace, key, 1), sent_chip(cx, &workspace, key, 2));
    wait_until(cx, window, |window, _| {
        window
            .try_find(notes_chip.clone())
            .is_some_and(|chip| chip.label() == Some("notes.md"))
            && window
                .try_find(log_chip.clone())
                .is_some_and(|chip| chip.label() == Some("build.log"))
    });
}

#[gpui_kit::test]
fn an_image_to_an_agent_without_images_says_it_cannot_go_and_send_is_blocked(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, recorded) = session_of(cx, &dir, &["--embedded-context"]);

    paste_in_composer(
        cx,
        window,
        &workspace,
        key,
        gpui_kit::ClipboardItem::new_image(&screenshot_png()),
    );
    wait_until(cx, window, |window, _| {
        painted(window).contains("This agent doesn't take images")
    });

    send(cx, window, &workspace, key, "what is wrong here?");
    let said = blocked_send(cx, window);
    assert!(
        said.contains("Pasted image") && said.contains("doesn't take images"),
        "Send says why: {said}"
    );
    assert_eq!(
        composer_text(cx, &workspace, key),
        "what is wrong here?",
        "the text kept"
    );
    assert_eq!(composer_chips(cx, window), ["Pasted image"], "the chip kept");
    assert!(prompts_received(&recorded).is_empty(), "nothing sent");

    // Its × removes it: the message goes.
    click(cx, window, child_of("session-attachment-0", "remove"));
    assert_eq!(composer_chips(cx, window), Vec::<String>::new());
    let input = composer_input(cx, &workspace, key);
    cx.update_window(window, |_, window, cx| {
        let focus = gpui_kit::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&focus, cx);
        window.press("enter", cx);
    })
    .unwrap();
    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());
}

#[gpui_kit::test]
fn a_prompt_the_engine_refuses_keeps_the_composers_text_and_chips(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, recorded) = session_of(cx, &dir, &["--embedded-context"]);
    let notes = dir.0.join("notes.md");
    std::fs::write(&notes, "# Bug").unwrap();
    drop_on_composer(cx, window, std::slice::from_ref(&notes));
    wait_until(cx, window, |window, _| painted(window).contains("MD · 5 B · embedded"));
    // Gone before it is sent: the engine cannot read it.
    std::fs::remove_file(&notes).unwrap();

    send(cx, window, &workspace, key, "look at this");
    wait_until(cx, window, |window, _| {
        window
            .try_find(gpui_kit::ElementId::from(("session-problem", 0usize)))
            .is_some_and(|alert| alert.label().is_some_and(|said| said.contains("notes.md")))
    });
    assert_eq!(composer_text(cx, &workspace, key), "look at this", "the text back");
    assert_eq!(composer_chips(cx, window), ["notes.md"], "the chip back");
    // Looked at again: it says why it can't go now.
    wait_until(cx, window, |window, _| painted(window).contains("Can't be read"));
    assert!(prompts_received(&recorded).is_empty(), "nothing sent");
}

/// The id of the chip, in the transcript, of block `index` of the open session's first message
/// from the user, once it is read.
fn sent_chip(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
    key: SessionKey,
    index: usize,
) -> String {
    let model = session_model(cx, workspace, key);
    let mut seq = None;
    for _ in 0..500 {
        seq = entry_seq(cx, &model, |entry| {
            matches!(
                entry,
                gargouille_model::agent::Entry::Message {
                    role: gargouille_model::agent::MessageRole::User,
                    ..
                }
            )
        });
        if seq.is_some() {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    format!("sent-{}-{index}", seq.expect("the message is read"))
}

#[gpui_kit::test]
fn an_image_file_goes_as_an_image_and_a_pasted_svg_as_a_png(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, recorded) = session_of(cx, &dir, &["--image"]);
    let shot = dir.0.join("shot.png");
    std::fs::write(&shot, screenshot_png().bytes()).unwrap();
    drop_on_composer(cx, window, std::slice::from_ref(&shot));
    wait_until(cx, window, |window, _| {
        painted(window).contains("PNG · 780 B · as an image")
    });

    let svg =
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;
    let picture = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Svg, svg.as_bytes().to_vec());
    paste_in_composer(
        cx,
        window,
        &workspace,
        key,
        gpui_kit::ClipboardItem::new_image(&picture),
    );
    assert_eq!(composer_chips(cx, window), ["shot.png", "Pasted image"]);
    // Converted: a type models take.
    wait_until(cx, window, |window, _| {
        painted(window).matches("· as an image").count() == 2 && !painted(window).contains("SVG")
    });

    send(cx, window, &workspace, key, "content");
    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());
    let prompt = prompts_received(&recorded).remove(0);
    assert_eq!(prompt.matches(r#""type":"image""#).count(), 2, "{prompt}");
    assert!(prompt.contains("shot.png"), "the file's uri: {prompt}");
    assert!(!prompt.contains("svg"), "no SVG sent: {prompt}");
}

#[gpui_kit::test]
fn a_folder_or_a_file_too_large_to_embed_says_so_before_sending(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, recorded) = session_of(cx, &dir, &["--embedded-context"]);
    let big = dir.0.join("big.md");
    std::fs::File::create(&big).unwrap().set_len(9 * 1024 * 1024).unwrap();
    let folder = dir.0.join("folder");
    std::fs::create_dir_all(&folder).unwrap();
    drop_on_composer(cx, window, &[big, folder]);
    wait_until(cx, window, |window, _| {
        let text = painted(window);
        text.contains("Too large to send: 9 MB, up to 8 MB") && text.contains("Only files can be sent, not a folder")
    });

    send(cx, window, &workspace, key, "look");
    let said = blocked_send(cx, window);
    assert!(said.contains("big.md") && said.contains("Too large"), "{said}");
    assert_eq!(composer_text(cx, &workspace, key), "look");
    assert!(prompts_received(&recorded).is_empty(), "nothing sent");
}

#[gpui_kit::test]
fn enter_while_the_agent_works_sends_nothing_and_keeps_the_message(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace, key, recorded) = session_of(cx, &dir, &[]);
    // A turn that runs until it is cancelled.
    send(cx, window, &workspace, key, "wait");
    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());

    send(cx, window, &workspace, key, "and this");
    cx.run_until_parked();
    assert_eq!(composer_text(cx, &workspace, key), "and this", "kept");
    assert_eq!(prompts_received(&recorded).len(), 1, "no second prompt during the turn");
}

#[gpui_kit::test]
fn a_first_message_on_a_start_with_items_gives_them_before_its_attachments(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=3).map(|n| entry(n, Reason::ReviewRequested)).collect();
    let recorded = dir.0.join("prompts.jsonl");
    write_agents(&dir, &["--prompts-to", &recorded.display().to_string()]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        (1..=3).all(|n| window.try_find(row_id(n)).is_some())
    });
    // The draft of a session with items 3, 2 and 1: a file attached to its first message.
    draft_with_chosen(cx, window, &workspace, &[3, 2, 1]);
    let log = dir.0.join("build.log");
    std::fs::write(&log, "error: it failed").unwrap();
    drop_on(cx, window, "draft-composer", std::slice::from_ref(&log));
    wait_until(cx, window, |window, _| {
        chips_within(window, "draft-composer") == ["build.log"]
    });
    // What the user attached comes first, before the items the agent reads: never folded away.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let first = window
            .within("draft-composer")
            .find_all_by_role(Role::Group)
            .into_iter()
            .next()
            .and_then(|chip| chip.label().map(str::to_owned));
        assert_eq!(first.as_deref(), Some("build.log"));
    })
    .unwrap();

    send_draft(cx, window, "look");
    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());
    let prompt = prompts_received(&recorded).remove(0);
    let at = |said: &str| prompt.find(said).unwrap_or_else(|| panic!("{said} in {prompt}"));
    // The text, the items (their pages), then the attachment.
    assert!(at(r#""type":"text""#) < at("https://"), "{prompt}");
    assert!(
        prompt.rfind("https://").unwrap() < at(r#""name":"build.log""#),
        "{prompt}"
    );
    // Sent: the session's tab has no chip left; nothing is attached to its next message.
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    assert_eq!(composer_chips(cx, window), Vec::<String>::new());
}

/// What is attached while a draft's session starts stays for the next message: its session's
/// composer has it once started, what the first message took with it gone.
#[cfg(unix)]
#[gpui_kit::test]
fn what_is_attached_while_a_drafts_session_starts_follows(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let pids = dir.0.join("agent-pids");
    write_named_agents(&dir, &[("slow", "Slow", &slow_agent(&dir, &pids, "1"))], "slow");
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    let [first, second] = ["first.md", "second.md"].map(|name| dir.0.join(name));
    std::fs::write(&first, "one").unwrap();
    std::fs::write(&second, "two").unwrap();
    drop_on(cx, window, "draft-composer", std::slice::from_ref(&first));
    send_draft(cx, window, "read it");
    // Copied and pasted: a file dropped after a key press is lost (#719).
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let composer = shell.active_draft().unwrap().read(cx).composer().clone();
        let attached = gargouille_ui::Attached::File(second.clone());
        composer.update(cx, |_, cx| {
            cx.emit(gargouille_ui::ComposerEvent::Attach(vec![attached]));
        });
    });
    wait_until(cx, window, |window, _| {
        chips_within(window, "draft-composer") == ["second.md"]
    });
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    wait_until(cx, window, |window, _| chips_in(window) == ["second.md"]);
}

#[gpui_kit::test]
fn a_mention_survives_a_refused_send_and_its_item_goes_with_the_next(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=3).map(|n| entry(n, Reason::ReviewRequested)).collect();
    let recorded = dir.0.join("prompts.jsonl");
    write_agents(
        &dir,
        &["--embedded-context", "--prompts-to", &recorded.display().to_string()],
    );
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        (1..=3).all(|n| window.try_find(row_id(n)).is_some())
    });
    // The draft of a session with items 1 and 2: its first message gives them, and those it
    // mentions.
    let key3 = key(3).to_string();
    draft_with_chosen(cx, window, &workspace, &[2, 1]);
    let notes = dir.0.join("notes.md");
    std::fs::write(&notes, "# Bug").unwrap();
    drop_on(cx, window, "draft-composer", std::slice::from_ref(&notes));
    wait_until(cx, window, |window, _| {
        chips_within(window, "draft-composer") == ["notes.md"]
    });
    // Gone before it is sent: the message is refused, before any agent starts.
    std::fs::remove_file(&notes).unwrap();

    // Item 3 mentioned by its page, pasted: an item in the field.
    send_draft(cx, window, "compare https://example.com/acme/widget/pull/3 ");
    wait_until(cx, window, |window, _| {
        window.try_find(gpui_kit::ElementId::from("draft-problem")).is_some()
    });
    assert!(prompts_received(&recorded).is_empty(), "nothing sent");
    let (mentions, text) = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let draft = shell.active_draft().unwrap().read(cx);
        let input = draft.composer().read(cx).input().read(cx);
        let mentions: Vec<String> = input
            .tokens()
            .iter()
            .map(|span| span.token().id().to_string())
            .collect();
        (mentions, input.value().to_string())
    });
    assert_eq!(mentions, [key3], "the mention is still an item");
    assert!(text.starts_with("compare "), "{text}");
    assert_eq!(
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            chips_within(window, "draft-composer")
        })
        .unwrap(),
        ["notes.md"],
        "what was attached stays"
    );

    // Without the file, the message goes, with the item it mentions.
    click(cx, window, child_of("session-attachment-0", "remove"));
    let input = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell
            .active_draft()
            .unwrap()
            .read(cx)
            .composer()
            .read(cx)
            .input()
            .clone()
    });
    cx.update_window(window, |_, window, cx| {
        let focus = gpui_kit::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&focus, cx);
        window.press("enter", cx);
    })
    .unwrap();
    wait_until(cx, window, |_, _| !prompts_received(&recorded).is_empty());
    let prompt = prompts_received(&recorded).remove(0);
    assert!(prompt.contains("/pull/3"), "item 3 given: {prompt}");
}

/// Why the open session's composer's Send is blocked, once drawn: it can't be clicked, and its
/// description says why.
fn blocked_send(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let send = window.find((gpui_kit::ElementId::from("session-composer"), "send"));
        assert_eq!(send.disabled(), Some(true), "Send can't be clicked");
        send.description().unwrap_or_default().to_owned()
    })
    .unwrap()
}
