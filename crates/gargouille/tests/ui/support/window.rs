//! Driving a window: clicking, typing, the keyboard, menus, dialogs, the palette; what it says.

use std::time::Duration;

use gargouille_model::ItemKey;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Role, TestAppContext, Window};

use super::wait_until;

/// The entries of the menu open: what each says, and whether it can be chosen.
pub fn menu_entries(window: &Window) -> Vec<(String, bool)> {
    window
        .find_all_by_role(Role::MenuItem)
        .iter()
        .filter_map(|item| Some((item.label()?.to_owned(), item.disabled() != Some(true))))
        .collect()
}

/// Chooses the entry of the menu open that says `label`.
pub fn choose(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        // Among the menu's items only: the title bar's Close (Windows') says "Close" too.
        let item = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| item.label() == Some(label))
            .unwrap_or_else(|| panic!("an entry {label}: {:?}", menu_entries(window)));
        let id = item.path().last().unwrap().clone();
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

pub fn entries(said: &[(&str, bool)]) -> Vec<(String, bool)> {
    said.iter().map(|(label, can)| ((*label).to_owned(), *can)).collect()
}

/// Confirms the alert dialog open.
pub fn confirm(cx: &mut TestAppContext, window: AnyWindowHandle) {
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
}

/// The text painted under `scope`, each run as drawn.
pub fn texts_in(window: &Window, scope: &gpui_kit::ElementId) -> Vec<String> {
    gpui_kit::base::test_support::texts(window)
        .into_iter()
        .filter(|text| text.path().contains(scope))
        .map(|text| text.text().to_owned())
        .collect()
}

/// The dialog on top: its painted text.
pub fn dialog_text(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        painted(window)
    })
    .unwrap()
}

/// The desktop leaves the window's decorations to the app, as GNOME on Wayland does.
pub fn decorate_client_side(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.simulate_window_decorations_change(
        window,
        gpui_kit::Decorations::Client {
            tiling: gpui_kit::Tiling::default(),
        },
    );
    cx.run_until_parked();
}

/// The platform's modifier for the app's shortcuts.
#[cfg(target_os = "macos")]
pub const SECONDARY: &str = "cmd";

#[cfg(not(target_os = "macos"))]
pub const SECONDARY: &str = "ctrl";

/// Clicks `id`, after a frame.
pub fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<gpui_kit::ElementId>) {
    let id = id.into();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Types `text` at the end of the text field `id`.
pub fn type_in(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str, text: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.input(text, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// The dialog's action at `index`: Cancel is 0, what it is for 1.
pub fn dialog_action(index: usize) -> gpui_kit::ElementId {
    gpui_kit::ElementId::from(("dialog-action", index))
}

/// The value the element `id` says, once it is drawn.
pub fn said(window: &Window, id: impl Into<gpui_kit::ElementId>) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.value().map(str::to_owned))
}

/// The text painted in the window's last frame.
pub fn painted(window: &Window) -> String {
    gpui_kit::base::test_support::texts(window)
        .iter()
        .map(|text| text.text().to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn child(id: &'static str, part: &'static str) -> gpui_kit::ElementId {
    gpui_kit::ElementId::from((gpui_kit::ElementId::from(id), part))
}

/// Whether the element `id`, or a control in it, has the focus.
pub fn focused(cx: &mut TestAppContext, window: AnyWindowHandle, id: &gpui_kit::ElementId) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .elements()
            .iter()
            .any(|element| element.focused() == Some(true) && element.path().contains(id))
    })
    .unwrap()
}

/// Presses Tab until the field of composer `composer` has the focus: past what is attached to it.
#[track_caller]
pub fn tab_to_field(cx: &mut TestAppContext, window: AnyWindowHandle, composer: &str) {
    let composer = gpui_kit::ElementId::Name(composer.to_owned().into());
    let in_field = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.elements().iter().any(|element| {
                element.focused() == Some(true)
                    && element.role() == Some(Role::MultilineTextInput)
                    && element.path().contains(&composer)
            })
        })
        .unwrap()
    };
    for _ in 0..80 {
        if in_field(cx) {
            return;
        }
        cx.update_window(window, |_, window, cx| window.focus_next(cx)).unwrap();
        cx.run_until_parked();
    }
    panic!("Tab never reached the field of {composer:?}");
}

/// Presses Tab until `id`, or a control in it, has the focus.
#[track_caller]
pub fn tab_to(cx: &mut TestAppContext, window: AnyWindowHandle, id: &gpui_kit::ElementId) {
    for _ in 0..80 {
        if focused(cx, window, id) {
            return;
        }
        cx.update_window(window, |_, window, cx| window.focus_next(cx)).unwrap();
        cx.run_until_parked();
    }
    panic!("Tab never reached {id:?}");
}

/// Presses `key` as a hand does: on a window drawn since the focus last moved, down, then up.
/// gpui clicks the focused control as Enter or Space comes up: a disclosure, a chip, a button.
pub fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &'static str) {
    let keystroke = gpui_kit::Keystroke::parse(key).expect("a keystroke");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let down = gpui_kit::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        };
        window.dispatch_event(gpui_kit::InputEvent::to_platform_input(down), cx);
        window.dispatch_event(
            gpui_kit::InputEvent::to_platform_input(gpui_kit::KeyUpEvent { keystroke }),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
}

pub fn child_of(id: &str, part: &'static str) -> gpui_kit::ElementId {
    gpui_kit::ElementId::from((gpui_kit::ElementId::Name(id.to_owned().into()), part))
}

/// Whether the field of composer `composer` has the focus.
pub fn field_focused(cx: &mut TestAppContext, window: AnyWindowHandle, composer: &str) -> bool {
    let composer = gpui_kit::ElementId::Name(composer.to_owned().into());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.elements().iter().any(|element| {
            element.focused() == Some(true)
                && element.role() == Some(Role::MultilineTextInput)
                && element.path().contains(&composer)
        })
    })
    .unwrap()
}

/// Opens the menu of the button `id`: its items' labels and ids.
pub fn menu_items(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> Vec<(String, gpui_kit::ElementId)> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id.to_owned(), cx);
    })
    .unwrap();
    let mut items = Vec::new();
    wait_until(cx, window, |window, _| {
        items = window
            .find_all_by_role(Role::MenuItem)
            .iter()
            .filter_map(|item| Some((item.label()?.to_owned(), item.path().last()?.clone())))
            .collect();
        !items.is_empty()
    });
    items
}

pub fn labels(items: &[(String, gpui_kit::ElementId)]) -> Vec<&str> {
    items.iter().map(|(label, _)| label.as_str()).collect()
}

/// Closes the menu open.
pub fn close_menu(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.find_all_by_role(Role::MenuItem).is_empty()
    });
}

/// The label of element `id`, once it has one.
pub fn label_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<gpui_kit::ElementId>) -> String {
    let id = id.into();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).label().unwrap_or_default().to_owned()
    })
    .unwrap()
}

/// Whether element `id` is drawn.
pub fn shown(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<gpui_kit::ElementId>) -> bool {
    let id = id.into();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

/// Chooses the entry `label` of the menu open.
pub fn choose_in_menu(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    items: &[(String, gpui_kit::ElementId)],
    label: &str,
) {
    let id = items
        .iter()
        .find(|(said, _)| said == label)
        .map_or_else(|| panic!("an entry {label}"), |(_, id)| id.clone());
    cx.update_window(window, |_, window, cx| window.click(id, cx)).unwrap();
}

/// The value of the text field `id`, as last drawn.
pub fn value_in(window: &Window, id: &'static str) -> String {
    let id = gpui_kit::ElementId::from(id);
    window
        .elements()
        .iter()
        .filter(|element| element.path().contains(&id))
        .find_map(|element| element.value().map(str::to_owned))
        .unwrap_or_default()
}

/// What the field of composer `composer` holds: not what is attached to it.
pub fn field_value(window: &Window, composer: &'static str) -> String {
    let composer = gpui_kit::ElementId::from(composer);
    window
        .elements()
        .iter()
        .filter(|element| element.role() == Some(Role::MultilineTextInput) && element.path().contains(&composer))
        .find_map(|element| element.value().map(str::to_owned))
        .unwrap_or_default()
}

/// Writes `text` in the text field `id`, over what it holds.
pub fn write_in(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str, text: &str) {
    cx.update_window(window, |_, window, cx| {
        window.click(id, cx);
        window.press(&format!("{SECONDARY}-a"), cx);
        window.input(text, cx);
    })
    .unwrap();
}

/// The labels of the menu items open.
pub fn open_menu(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::MenuItem)
        .iter()
        .filter_map(|item| item.label().map(str::to_owned))
        .collect()
}

/// The labels of the menu `open` opens; closes it.
pub fn shown_menu(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    open: impl FnOnce(&mut Window, &mut App),
) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        open(window, cx);
    })
    .unwrap();
    let mut shown = Vec::new();
    wait_until(cx, window, |window, _| {
        shown = window
            .find_all_by_role(Role::MenuItem)
            .iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect();
        !shown.is_empty()
    });
    close_menu(cx, window);
    shown
}

/// Clicks the button (or menu item) labelled `label`, once drawn.
pub fn click_labelled(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    let mut found = None;
    wait_until(cx, window, |window, _| {
        found = window
            .elements()
            .into_iter()
            .find(|element| {
                element.label() == Some(label) && matches!(element.role(), Some(Role::Button | Role::MenuItem))
            })
            .and_then(|element| element.path().last().cloned());
        found.is_some()
    });
    click(cx, window, found.unwrap());
}

/// The text painted in element `id`, once drawn.
pub fn said_label(window: &Window, id: impl Into<gpui_kit::ElementId>) -> Option<String> {
    let id = id.into();
    let texts: Vec<String> = gpui_kit::base::test_support::texts(window)
        .into_iter()
        .filter(|text| text.path().contains(&id))
        .map(|text| text.text().to_owned())
        .collect();
    (!texts.is_empty()).then(|| texts.join(" "))
}

/// What the image preview says it shows ("The button, 2 of 5 · …"), while it is open.
pub fn preview_caption(window: &mut Window, cx: &mut App) -> Option<String> {
    window.render_frame(cx);
    window
        .try_find("image-preview-caption")
        .map(|caption| caption.label().unwrap_or_default().to_owned())
}

/// Waits for the image preview to say it shows `start`….
#[track_caller]
pub fn wait_for_preview(cx: &mut TestAppContext, window: AnyWindowHandle, start: &str) {
    let mut said = None;
    for _ in 0..500 {
        cx.run_until_parked();
        said = preview_caption_of(cx, window);
        if said.as_ref().is_some_and(|said| said.starts_with(start)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the preview says {said:?}, not {start:?}");
}

/// The drawn link to an image named `name`, the `nth` of that name.
pub fn image_link(window: &mut Window, cx: &mut App, name: &str, nth: usize) -> Option<gpui_kit::ElementId> {
    window.render_frame(cx);
    window
        .find_all_by_role(Role::Link)
        .iter()
        .filter(|link| link.label() == Some(name))
        .nth(nth)
        .and_then(|link| link.path().last().cloned())
}

/// [`preview_caption`] in `window`.
pub fn preview_caption_of(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, cx| preview_caption(window, cx))
        .unwrap()
}

/// Clicks `id` with `modifiers` held (Ctrl/Cmd: `secondary`, Shift).
pub fn click_with(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<gpui_kit::ElementId>,
    modifiers: gpui_kit::Modifiers,
) {
    let id = id.into();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click_with_options(id, gpui_kit::test::ClickOptions::new().with_modifiers(modifiers), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Ctrl or Cmd, as the platform toggles a row.
pub fn secondary_key(cx: &mut TestAppContext) -> gpui_kit::Modifiers {
    cx.update(|cx| gpui_kit::Modifiers::secondary_key(cx))
}

/// Puts the focus in the palette with its keys, and types `text` there.
pub fn palette_find(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-k"));
    if !text.is_empty() {
        cx.simulate_input(window, text);
    }
    cx.run_until_parked();
}

/// Whether the palette's results hang under its field: its field then shows Escape's key.
pub fn palette_open(window: &Window) -> bool {
    window.try_find(child("palette", "escape")).is_some()
}

/// The rows of the palette's section `section`, as drawn: each one's name.
pub fn palette_rows(window: &Window, section: &str) -> Vec<String> {
    (0..)
        .map_while(|at| window.try_find(format!("palette-{section}-{at}")))
        .map(|row| row.label().unwrap_or_default().to_owned())
        .collect()
}

/// The keys a row of the palette's section `section` shows, by row.
pub fn palette_keys(window: &Window, section: &str) -> Vec<Option<String>> {
    (0..)
        .map_while(|at| window.try_find(format!("palette-{section}-{at}")).map(|_| at))
        .map(|at| {
            let row = gpui_kit::ElementId::Name(format!("palette-{section}-{at}").into());
            window
                .try_find(gpui_kit::ElementId::from((row, "keys")))
                .and_then(|keys| keys.label().map(str::to_owned))
        })
        .collect()
}

/// The row of `key` in a margin's linked list.
pub fn link_id(key: &ItemKey) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("link-{key}").into())
}
