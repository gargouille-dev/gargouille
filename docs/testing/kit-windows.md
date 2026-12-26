# Kit window tests

Each component's behaviour is tested in a real window, apart from the app: one file per
component or family in `crates/ui/tests/` (`alert_dialog.rs`, `search_list.rs`, `title_bar.rs`,
`lazy_select.rs`, …). Each file starts with a `//!` saying what it holds true. These tests:

- **Set up:** draw a small view holding the component in a window with `#[gpui_kit::test]`, then
  find elements by their id and role (`gpui_kit::test::TestQueryExt`).
- **Use the keyboard as a user does:** `press` for Enter and Space, the window's keys for the
  rest. They check where the focus is after each step, not only what the component told its owner.
- **Check layout from the drawn bounds,** at more than one text size (`theme::set_text_size` 12,
  14 and 18) and both densities when the layout depends on them.
- **Never sleep:** what waits (a debounce, an animation) runs on the test's clock, which the test
  advances.
- **Fail on the code before the change:** a test for a bug is written first and seen failing,
  and the pull request says it did.

What the app does with a component (its own window, the engine) stays in the app's interaction
tests, `crates/gargouille/tests/ui/`.
