//! Starts Gargouille.

// Windows: a graphical program, so that starting it opens no console window (closing that window
// would end the app). Debug builds keep the console: `cargo run` shows the log. The cost: started
// from a terminal, a release build prints there only when its output is redirected or piped
// (docs/packaging.md). The programs it starts are given no console window either
// (`CREATE_NO_WINDOW`, where the agent and the engine start them). Not the tests: theirs print.
#![cfg_attr(all(windows, not(debug_assertions), not(test)), windows_subsystem = "windows")]
// Apple's linker warns that a debug build's `__eh_frame` passes the 16 MB its compact unwind
// table can point into: unwinding then reads the DWARF tables, which only slows a panic. The
// warning cannot be avoided short of dropping the compact unwind table (`-no_compact_unwind`,
// which on arm64 leaves most functions with no unwind information at all) or optimising the
// UI stack in the `ci` profile, so it is allowed for this binary on macOS only.
#![cfg_attr(
    target_os = "macos",
    allow(linker_messages, reason = "ld's oversized `__eh_frame` note on debug builds")
)]

use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Gargouille: a workbench for the notifications of GitHub, GitLab and Jira.
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Started at login: opens no window when Settings › Notifications says to start in the
    /// background (the tray icon and notifications only).
    #[arg(long)]
    login: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Checks for a newer version; installs it with --yes.
    Update {
        /// Install the newer version.
        #[arg(long)]
        yes: bool,
        /// Print the update channel (key id, endpoint) and how this copy was installed.
        #[arg(long, conflicts_with = "yes")]
        info: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(Command::Update { yes, info }) = cli.command {
        return match gargouille::app::update::run(yes, info) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error:#}");
                ExitCode::FAILURE
            }
        };
    }
    // To stderr and to a size-capped file in the state folder, at the level `RUST_LOG` says.
    let logs = gargouille_platform::Paths::detect(&gargouille_platform::AppIdentity::GARGOUILLE)
        .ok()
        .map(|paths| gargouille::app::diagnostics::logs_dir(&paths));
    if let Some(file) = gargouille::app::diagnostics::init(logs.as_deref()) {
        tracing::info!("logging to {}", file.display());
    }

    // One Gargouille at a time: started again while one runs (in the background, its window
    // closed), it asks that one to open its window and ends.
    let instance = match gargouille::claim_instance() {
        Ok(Some(instance)) => Some(instance),
        Ok(None) => {
            tracing::info!("Gargouille is already running: its window is asked to open");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            tracing::warn!("cannot tell whether Gargouille is already running: {error:#}");
            None
        }
    };

    let after_quitting = gargouille_update::AfterQuitting::default();
    let leaving = after_quitting.clone();
    let application = gpui_kit::application().with_assets(gargouille_ui::Assets);
    // macOS: the Dock icon clicked, or the app opened again, while it runs without a window.
    application.on_reopen(gargouille::reopen);
    application.run(move |cx| {
        // The event loop may never hand control back (macOS ends the process itself): a start that
        // fails exits here, with a failure.
        let fail = |error: anyhow::Error| -> ! {
            tracing::error!("cannot start: {error:#}");
            std::process::exit(1);
        };
        let opening = match gargouille::init(cx).and_then(|()| gargouille::Setup::detect(gargouille::source_kinds())) {
            Ok(mut setup) => {
                setup.after_quitting = leaving;
                gargouille::start(std::sync::Arc::new(setup), instance, cli.login, cx)
            }
            Err(error) => fail(error),
        };
        // The window opens asynchronously.
        #[allow(
            clippy::disallowed_methods,
            reason = "one-shot: the app's start, which owns nothing to hold it"
        )]
        cx.spawn(async move |_| match opening.await {
            Ok(true) => tracing::info!("window opened"),
            Ok(false) => tracing::info!("started in the background"),
            Err(error) => fail(error),
        })
        .detach();
    });
    // Windows: the app can be replaced only now.
    if let Err(error) = after_quitting.install() {
        tracing::error!("cannot install the version downloaded: {error:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
