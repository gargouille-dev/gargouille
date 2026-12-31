//! What is done step by step, on its card: each step said with how it goes and its time, the
//! failed one's reason at once; the keyboard folds the card and reaches its action.

use gargouille_ui::test_support::press;
use gargouille_ui::{Button, CardStep, LineStatus, StepsCard};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{Context, Entity, Role, TestAppContext, VisualTestContext, Window, div};

#[derive(Default)]
struct Start {
    stopped: usize,
}

impl Render for Start {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            StepsCard::new("start", "Starting", LineStatus::Running)
                .time("1m")
                .step(CardStep::new("look", "Looked for it", LineStatus::Done, "done").time("1s"))
                .step(
                    CardStep::new("clone", "Couldn't clone it", LineStatus::Failed, "failed")
                        .time("59s")
                        .reason("No network"),
                )
                .step(CardStep::new("agent", "Start the agent", LineStatus::Pending, "to do"))
                .action(Button::new("stop", "Stop").on_click(cx.listener(|start, _, _, cx| {
                    start.stopped += 1;
                    cx.notify();
                }))),
        )
    }
}

fn start(cx: &mut TestAppContext) -> (Entity<Start>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    cx.add_window_view(|_, _| Start::default())
}

/// The roles of what is named `label`.
fn roles(cx: &mut VisualTestContext, label: &str) -> Vec<Role> {
    cx.update(|window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_label(label)
            .into_iter()
            .filter_map(|element| element.role())
            .collect()
    })
}

#[gpui_kit::test]
fn a_step_is_said_with_how_it_goes_and_its_time(cx: &mut TestAppContext) {
    let (_, cx) = start(cx);
    for name in [
        "Looked for it, done, 1s",
        "Couldn't clone it, failed, 59s",
        "Start the agent, to do",
    ] {
        assert_eq!(roles(cx, name), [Role::ListItem], "{name}");
    }
    assert_eq!(
        roles(cx, "No network"),
        [Role::Alert],
        "why a step failed is said at once"
    );
}

#[gpui_kit::test]
fn the_keyboard_folds_the_card_and_its_action_is_a_button_of_its_own(cx: &mut TestAppContext) {
    let (start, cx) = start(cx);
    let step = "Looked for it, done, 1s";
    cx.update(|window, cx| window.focus_next(cx));
    press(cx, "enter");
    assert!(roles(cx, step).is_empty(), "Enter on its header folds it");
    press(cx, "space");
    assert_eq!(roles(cx, step).len(), 1, "Space unfolds it");
    cx.update(|window, cx| window.focus_next(cx));
    press(cx, "enter");
    assert_eq!(start.read_with(cx, |start, _| start.stopped), 1);
    assert_eq!(roles(cx, step).len(), 1, "its action does not fold it");
}
