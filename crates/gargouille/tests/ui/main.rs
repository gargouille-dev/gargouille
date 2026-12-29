//! The main window, driven like a user would: through roles, labels and clicks, on a real
//! engine reading a fake source.
//!
//! One binary: each would link the whole UI stack again. A module per part of the app; a helper
//! is beside the tests that need it, in the parent module when several of its children do, and in
//! `support` when unrelated modules do.

// Apple's linker warns that this test binary's `__eh_frame` passes the 16 MB its compact unwind
// table can point into (19.6 MB in the `ci` profile, 17 MB in `dev`, measured on macos-26 with
// ld-1267): unwinding a function past that mark reads the DWARF tables, which only slows a panic.
// As for the app's binary (`src/main.rs`), the alternatives are worse: `-no_compact_unwind`
// leaves most arm64 functions with no unwind information, `-no_keep_dwarf_unwind` is obsolete
// in ld-prime, and the size is the UI stack's, linked into every test of the window. Allowed for
// this test binary on macOS only.
#![cfg_attr(
    target_os = "macos",
    allow(linker_messages, reason = "ld's oversized `__eh_frame` note on a large test binary")
)]

mod background;
mod briefs;
mod engine;
mod frame;
mod images;
mod inbox;
mod item;
mod links;
mod notifications;
mod palette;
mod review;
mod sessions;
mod settings;
mod several_items;
mod stacks;
mod status_bar;
mod support;
mod tabs;
mod tray;
mod updates;
mod views;
