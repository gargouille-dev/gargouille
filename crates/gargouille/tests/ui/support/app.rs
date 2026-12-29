//! The app on files of the test's own: set up, opened, waited for, started again.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use gargouille::{Setup, Workspace};
use gargouille_model::Timestamp;
use gargouille_platform::{ProgramPath, Programs};
use gargouille_update::{AfterQuitting, Updates};
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, TestAppContext, Window};

use super::{Fake, FakeDesktop, FakeKind, FakeLlm, FakePictures, FakeVault, SOURCES, child};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "gargouille-ui-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            Timestamp::now().0
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The app's files in `dir`, with `sources` as `sources.toml`; the fake source, an in-memory vault.
pub fn setup(dir: &TempDir, fake: &Arc<Fake>, sources: &str) -> Arc<Setup> {
    setup_with_git(dir, fake, sources, Vec::new())
}

/// [`setup`] on `desktop`.
pub fn setup_on(dir: &TempDir, fake: &Arc<Fake>, desktop: Arc<FakeDesktop>) -> Arc<Setup> {
    setup_full(dir, fake, SOURCES, Vec::new(), desktop)
}

/// [`setup`], Gargouille's git run with `git_environment`.
pub fn setup_with_git(
    dir: &TempDir,
    fake: &Arc<Fake>,
    sources: &str,
    git_environment: Vec<(String, String)>,
) -> Arc<Setup> {
    setup_full(dir, fake, sources, git_environment, Arc::new(FakeDesktop::default()))
}

pub fn setup_full(
    dir: &TempDir,
    fake: &Arc<Fake>,
    sources: &str,
    git_environment: Vec<(String, String)>,
    desktop: Arc<FakeDesktop>,
) -> Arc<Setup> {
    let path = dir.0.join("sources.toml");
    std::fs::write(&path, sources).unwrap();
    Arc::new(Setup {
        sources: path,
        agents: dir.0.join("agents.toml"),
        providers: dir.0.join("providers.toml"),
        database: dir.0.join("gargouille.db"),
        ui_state: dir.0.join("state").join("ui.toml"),
        notifications: dir.0.join("notifications.toml"),
        settings: dir.0.join("settings.toml"),
        kinds: vec![Arc::new(FakeKind(Arc::clone(fake)))],
        vault: Arc::new(FakeVault::default()),
        llm: Arc::new(FakeLlm::default()),
        avatars: dir.0.join("avatars"),
        images: dir.0.join("images"),
        pictures: Arc::new(FakePictures(Arc::clone(fake))),
        poll_interval: Duration::from_secs(3600),
        git_environment,
        // Programs are looked up in the test's own `bin` (see `fake_login_cli`), never the user's:
        // the login shell's `PATH`, as resolved, without a shell.
        programs: Programs::fixed(ProgramPath::new(dir.0.join("bin").into_os_string(), None)),
        desktop,
        updates: Updates::Nobody,
        after_quitting: AfterQuitting::default(),
        // The user's clones are never looked for in a test.
        home: None,
    })
}

pub fn open(cx: &mut TestAppContext, setup: Arc<Setup>) -> AnyWindowHandle {
    open_workspace(cx, setup).0
}

pub fn open_workspace(cx: &mut TestAppContext, setup: Arc<Setup>) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    // The engine answers from its own threads, in real time: the test is not deterministic in
    // that, and says so.
    cx.executor().allow_parking();
    let opening = cx.update(|cx| {
        gargouille::init(cx).expect("the app sets up");
        // No motion: toasts appear at once instead of sliding in on the test clock.
        cx.set_reduce_motion(true);
        gargouille::open_main_window(setup, cx)
    });
    // The window opens asynchronously: it is open once the executor settles.
    cx.run_until_parked();
    let (window, workspace) = futures::FutureExt::now_or_never(opening)
        .expect("the main window opened")
        .expect("the main window opens");
    assert!(window.downcast::<Root>().is_some(), "a gpui-kit Root");
    // In front, as the platform puts a window just opened: the user is in it.
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    (window, workspace)
}

/// Renders until `check` holds; the engine answers from its own threads, in real time.
#[track_caller]
pub fn wait_until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    mut check: impl FnMut(&mut Window, &mut App) -> bool,
) {
    for _ in 0..500 {
        cx.run_until_parked();
        let holds = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                check(window, cx)
            })
            .unwrap();
        if holds {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the window never got there");
}

/// The engine `workspace` runs, as a weak reference: it is gone once nothing holds it.
pub fn weak_engine(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
) -> std::sync::Weak<gargouille_engine::Engine> {
    let engine = engine(cx, workspace);
    Arc::downgrade(&engine)
}

/// The user closes the main window, as its close button does: `true` when it closed (the
/// platform removes it then, as the test platform does not).
pub fn close_window(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    let closes = gpui_kit::VisualTestContext::from_window(window, cx).simulate_close();
    if closes {
        cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    }
    cx.run_until_parked();
    closes
}

/// What runs, window or not.
pub fn background(cx: &mut TestAppContext) -> gpui_kit::Entity<gargouille::app::background::Background> {
    cx.update(|cx| gargouille::app::background::Background::global(cx).expect("Gargouille runs"))
}

/// What its notifications' settings page shows: `notifications.toml`, a pause, the desktop's grant.
pub fn notices(
    cx: &mut TestAppContext,
) -> gpui_kit::Entity<gargouille::config::shared_notifications::SharedNotifications> {
    let background = background(cx);
    cx.update(|cx| background.read(cx).notices().clone())
}

/// The main window, while it is open.
pub fn main_window(cx: &mut TestAppContext) -> Option<AnyWindowHandle> {
    let background = background(cx);
    cx.update(|cx| background.read(cx).window())
}

/// Whether the engine still runs.
pub fn engine_runs(cx: &mut TestAppContext) -> bool {
    let background = background(cx);
    cx.update(|cx| background.read(cx).runner().read(cx).engine().is_some())
}

/// Lets the engine and the window go on for a while: what is not done by then is not coming.
pub fn settle(cx: &mut TestAppContext) {
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The user leaves the window for another app.
pub fn leave(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let focused = cx
        .update_window(window, |_, window, _| window.is_window_active())
        .unwrap();
    assert!(focused, "the window starts focused");
    gpui_kit::VisualTestContext::from_window(window, cx).deactivate_window();
    let focused = cx
        .update_window(window, |_, window, _| window.is_window_active())
        .unwrap();
    assert!(!focused, "the user is away");
}

/// The window's title.
pub fn title(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    cx.run_until_parked();
    gpui_kit::VisualTestContext::from_window(window, cx)
        .window_title()
        .unwrap_or_default()
}

/// Reads the sources now.
pub fn read_now(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>) {
    cx.update(|cx| workspace.read(cx).engine().expect("the engine runs").sync_now());
}

/// Lets the window save what changed (it waits a moment, so a drag writes once).
pub fn let_it_save(cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
}

pub fn ui_state_file(dir: &TempDir) -> PathBuf {
    dir.0.join("state").join("ui.toml")
}

pub fn engine_of(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>) -> Option<usize> {
    cx.update(|cx| workspace.read(cx).engine().map(|engine| Arc::as_ptr(engine) as usize))
}

/// The window's engine.
pub fn engine(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>) -> Arc<gargouille_engine::Engine> {
    cx.update(|cx| Arc::clone(workspace.read(cx).engine().expect("the engine started")))
}

/// Renders until `check` holds, the test's clock moving on meanwhile: the asks for items not held
/// settle ([`gargouille::state::QUIET`]) before they are read.
#[track_caller]
pub fn wait_with_clock(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    mut check: impl FnMut(&mut Window, &mut App) -> bool,
) {
    for _ in 0..500 {
        cx.executor().advance_clock(gargouille::state::QUIET);
        cx.run_until_parked();
        let holds = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                check(window, cx)
            })
            .unwrap();
        if holds {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the window never got there");
}

/// The window with its title bar, where the palette's field sits: in every window, decorated by
/// the system (as the test platform's are) or by the app.
pub fn open_with_palette(cx: &mut TestAppContext, setup: Arc<Setup>) -> AnyWindowHandle {
    let window = open(cx, setup);
    wait_until(cx, window, |window, _| {
        window.try_find(child("palette", "field")).is_some()
    });
    window
}

/// Closes `window`, and opens one on `setup`: with the same one, the engine kept running; with
/// another on the same files, Gargouille started again, its engine and all.
pub fn start_again(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: gpui_kit::Entity<Workspace>,
    setup: Arc<Setup>,
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    drop(workspace);
    cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    open_workspace(cx, setup)
}

pub fn with_shell(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    act: impl FnOnce(&mut gargouille::shell::Shell, &mut Window, &mut gpui_kit::Context<gargouille::shell::Shell>),
) {
    let shell = cx.update(|cx| workspace.read(cx).shell().expect("the engine started").clone());
    cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| act(shell, window, cx));
    })
    .unwrap();
    cx.run_until_parked();
}
