//! The fake desktop: its tray, what it allows, the notifications posted.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gargouille_platform::desktop::Desktop;
use gargouille_platform::tray::{Tray, TrayMenu};
use gpui_kit::TestAppContext;

use super::notices;

/// What the fake desktop answers when asked to let Gargouille run in the background.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum DesktopAnswer {
    /// Yes.
    #[default]
    Allows,
    /// No.
    Refuses,
    /// It cannot be asked.
    Unreachable,
}

/// The desktop: a tray that keeps the menu it shows, and what is chosen in it.
#[derive(Default)]
pub struct FakeDesktop {
    /// Whether the desktop shows tray icons.
    pub shown: bool,
    /// What the tray shows, while it is there.
    pub menu: Arc<Mutex<Option<TrayMenu>>>,
    /// Where what is chosen goes.
    pub chosen: Mutex<Option<gargouille_platform::desktop::Chosen>>,
    /// What it answers when asked to let Gargouille run in the background.
    pub answer: DesktopAnswer,
    /// Each time it was asked to run in the background: whether to start at login.
    pub asked: Arc<Mutex<Vec<bool>>>,
    /// When set, each answer waits until the test sends it (in the order asked).
    pub hold_answers: bool,
    /// The answers held, in the order asked.
    pub held: Mutex<Vec<futures::channel::oneshot::Sender<()>>>,
}

pub struct FakeTray(pub Arc<Mutex<Option<TrayMenu>>>);

impl Tray for FakeTray {
    fn show(&mut self, menu: &TrayMenu) -> Result<(), gargouille_platform::tray::TrayError> {
        *self.0.lock().unwrap() = Some(menu.clone());
        Ok(())
    }
}

impl Drop for FakeTray {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
}

impl Desktop for FakeDesktop {
    fn tray(
        &self,
        _: &str,
        chosen: gargouille_platform::desktop::Chosen,
    ) -> Result<Box<dyn Tray>, gargouille_platform::tray::TrayError> {
        *self.chosen.lock().unwrap() = Some(chosen);
        Ok(Box::new(FakeTray(Arc::clone(&self.menu))))
    }

    fn tray_shown(&self) -> gargouille_platform::desktop::Asked<bool> {
        let shown = self.shown;
        Box::pin(async move { shown })
    }

    fn run_in_background(
        &self,
        at_login: bool,
        _: String,
    ) -> gargouille_platform::desktop::Asked<Result<gargouille_platform::login::Grant, String>> {
        self.asked.lock().unwrap().push(at_login);
        let refused = self.answer == DesktopAnswer::Refuses;
        let held = self.hold_answers.then(|| {
            let (answer, held) = futures::channel::oneshot::channel();
            self.held.lock().unwrap().push(answer);
            held
        });
        let unreachable = self.answer == DesktopAnswer::Unreachable;
        Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            if unreachable {
                return Err("no portal".to_owned());
            }
            Ok(gargouille_platform::login::Grant {
                background: !refused,
                at_login: at_login && !refused,
            })
        })
    }
}

impl FakeDesktop {
    /// What the tray shows now.
    pub fn menu(&self) -> Option<TrayMenu> {
        self.menu.lock().unwrap().clone()
    }

    /// The user chooses `id` in the tray's menu (`None`: clicks the icon).
    pub fn choose(&self, id: Option<&str>) {
        let chosen = self.chosen.lock().unwrap();
        (chosen.as_ref().expect("a tray was shown"))(id.map(str::to_owned));
    }
}

/// Waits until the tray's menu holds.
#[track_caller]
pub fn wait_tray(cx: &mut TestAppContext, desktop: &FakeDesktop, check: impl Fn(&TrayMenu) -> bool) -> TrayMenu {
    for _ in 0..500 {
        cx.run_until_parked();
        if let Some(menu) = desktop.menu()
            && check(&menu)
        {
            return menu;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the tray shows {:#?}", desktop.menu());
}

/// What the desktop allows, once it answered.
#[track_caller]
pub fn wait_grant(cx: &mut TestAppContext) -> gargouille_platform::login::Grant {
    let notices = notices(cx);
    for _ in 0..500 {
        cx.run_until_parked();
        if let Some(grant) = cx.update(|cx| notices.read(cx).grant().cloned()) {
            return grant.expect("the desktop was asked");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the desktop was never asked");
}

/// The system notifications posted so far: their titles and bodies.
pub fn posted(cx: &mut TestAppContext) -> Vec<(String, String)> {
    cx.run_until_parked();
    cx.shown_system_notifications()
        .into_iter()
        .map(|note| (note.title.to_string(), note.body.to_string()))
        .collect()
}

/// Waits until `count` system notifications were posted.
#[track_caller]
pub fn wait_posted(cx: &mut TestAppContext, count: usize) {
    for _ in 0..500 {
        if posted(cx).len() >= count {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{} posted, not {count}", posted(cx).len());
}

/// The user clicks the last system notification posted.
pub fn click_posted(cx: &mut TestAppContext) {
    let tag = cx
        .shown_system_notifications()
        .last()
        .expect("one was posted")
        .tag
        .clone();
    cx.simulate_system_notification_response(gpui_kit::SystemNotificationResponse { tag, action_id: None });
    cx.run_until_parked();
}
