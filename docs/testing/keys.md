# Pressing keys

Press Enter and Space as a hand does: down, then up (`gargouille_ui::test_support::press`, or the
app's `press` in `crates/gargouille/tests/ui/support/window.rs`). gpui clicks the focused control as the key comes
up, and controls act in their click handler only; `simulate_keystrokes("enter")` sends the key
down alone, so it misses what a real press does (a control acting twice went unseen that way).
Keys a control handles itself (the arrows, Delete, a text field's Enter) can be simulated as
before.
