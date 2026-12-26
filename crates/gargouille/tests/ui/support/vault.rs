//! The keychain, in memory.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use gargouille::Vault;
use gargouille_engine::TokenStore;

/// The keychain, in memory. A provider's key is removed only once `held` (when set) lets it.
#[derive(Default)]
pub struct FakeVault(
    pub Arc<Mutex<HashMap<String, String>>>,
    pub Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// When set, the next token deleted through `Vault` is deleted only once it lets it.
    pub Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
);

impl TokenStore for FakeVault {
    fn get<'a>(&'a self, account: &'a str) -> BoxFuture<'a, gargouille_engine::Result<Option<String>>> {
        let token = self.0.lock().unwrap().get(account).cloned();
        Box::pin(async move { Ok(token) })
    }

    fn put<'a>(&'a self, account: &'a str, secret: &'a str) -> BoxFuture<'a, gargouille_engine::Result<()>> {
        self.0.lock().unwrap().insert(account.to_owned(), secret.to_owned());
        Box::pin(async { Ok(()) })
    }

    fn remove<'a>(&'a self, account: &'a str) -> BoxFuture<'a, gargouille_engine::Result<()>> {
        let held = if account.starts_with("provider/") {
            self.1.lock().unwrap().take()
        } else {
            None
        };
        Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            self.0.lock().unwrap().remove(account);
            Ok(())
        })
    }
}

impl Vault for FakeVault {
    fn set(&self, account: String, secret: String) -> BoxFuture<'static, Result<(), String>> {
        self.0.lock().unwrap().insert(account, secret);
        Box::pin(async { Ok(()) })
    }

    fn delete(&self, account: String) -> BoxFuture<'static, Result<(), String>> {
        let Some(held) = self.2.lock().unwrap().take() else {
            self.0.lock().unwrap().remove(&account);
            return Box::pin(async { Ok(()) });
        };
        let tokens = Arc::clone(&self.0);
        Box::pin(async move {
            let _ = held.await;
            tokens.lock().unwrap().remove(&account);
            Ok(())
        })
    }

    fn has(&self, account: String) -> BoxFuture<'static, Result<bool, String>> {
        let has = self.0.lock().unwrap().contains_key(&account);
        Box::pin(async move { Ok(has) })
    }

    fn read(&self, account: String) -> BoxFuture<'static, Result<Option<String>, String>> {
        let secret = self.0.lock().unwrap().get(&account).cloned();
        Box::pin(async move { Ok(secret) })
    }
}
