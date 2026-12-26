//! What the stores' tests run on: a keychain in memory, and an engine on files of the test's own.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use gargouille_engine::{Engine, TokenStore};
use gargouille_platform::{ProgramPath, Programs};

use crate::config::setup::{Setup, Vault};

/// The keychain, in memory; a deletion fails while `locked`, and waits for `held` when set.
#[derive(Default)]
pub(super) struct Memory {
    kept: Mutex<HashMap<String, String>>,
    pub(super) locked: Mutex<bool>,
    pub(super) held: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    /// Done once, as a secret is next set: what changes meanwhile.
    pub(super) on_set: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Memory {
    /// The secret kept under `account`.
    pub(super) fn holds(&self, account: &str) -> Option<String> {
        self.kept.lock().unwrap().get(account).cloned()
    }
}

impl TokenStore for Memory {
    fn get<'a>(&'a self, account: &'a str) -> BoxFuture<'a, gargouille_engine::Result<Option<String>>> {
        let kept = self.holds(account);
        Box::pin(async move { Ok(kept) })
    }

    fn put<'a>(&'a self, account: &'a str, secret: &'a str) -> BoxFuture<'a, gargouille_engine::Result<()>> {
        self.kept.lock().unwrap().insert(account.to_owned(), secret.to_owned());
        Box::pin(async { Ok(()) })
    }

    fn remove<'a>(&'a self, account: &'a str) -> BoxFuture<'a, gargouille_engine::Result<()>> {
        self.kept.lock().unwrap().remove(account);
        Box::pin(async { Ok(()) })
    }
}

impl Vault for Memory {
    fn set(&self, account: String, secret: String) -> BoxFuture<'static, Result<(), String>> {
        self.kept.lock().unwrap().insert(account, secret);
        if let Some(meanwhile) = self.on_set.lock().unwrap().take() {
            meanwhile();
        }
        Box::pin(async { Ok(()) })
    }

    fn delete(&self, account: String) -> BoxFuture<'static, Result<(), String>> {
        if let Some(held) = self.held.lock().unwrap().take() {
            let _ = held.recv();
        }
        let locked = *self.locked.lock().unwrap();
        if !locked {
            self.kept.lock().unwrap().remove(&account);
        }
        Box::pin(async move { if locked { Err("locked".to_owned()) } else { Ok(()) } })
    }

    fn has(&self, account: String) -> BoxFuture<'static, Result<bool, String>> {
        let has = self.holds(&account).is_some();
        Box::pin(async move { Ok(has) })
    }

    fn read(&self, account: String) -> BoxFuture<'static, Result<Option<String>, String>> {
        let kept = self.holds(&account);
        Box::pin(async move { Ok(kept) })
    }
}

/// The app's files in `folder` and its tokens in `vault`: none of the user's own files, no program
/// found, no source kind.
pub(super) fn setup(folder: &Path, vault: &Arc<Memory>) -> Setup {
    let file = |name: &str| folder.join(name);
    Setup {
        agents: file("agents.toml"),
        sources: file("sources.toml"),
        providers: file("providers.toml"),
        notifications: file("notifications.toml"),
        settings: file("settings.toml"),
        ui_state: file("ui.toml"),
        database: file("gargouille.db"),
        avatars: file("avatars"),
        images: file("images"),
        vault: Arc::clone(vault) as Arc<dyn Vault>,
        programs: Programs::fixed(ProgramPath::new(OsString::new(), None)),
        ..Setup::detect(Vec::new()).unwrap()
    }
}

/// An engine on [`setup`].
pub(super) fn engine(folder: &Path, vault: &Arc<Memory>) -> Arc<Engine> {
    setup(folder, vault).start_engine().unwrap()
}
