//! Tokens and keys in the operating system's secret store, never in a file: the Secret Service on
//! Linux, the Keychain on macOS, the Credential Manager on Windows.

use crate::AppIdentity;

/// The app's entries in the system secret store, by account name (a connection id, `<id>:write`,
/// an LLM endpoint…).
#[derive(Debug, Clone, Copy)]
pub struct Keychain {
    service: &'static str,
}

/// The secret store refused or failed.
#[derive(Debug, thiserror::Error)]
#[error("secret store: {0}")]
pub struct SecretsError(String);

impl Keychain {
    /// The keychain of `app`: its entries are filed under its id.
    #[must_use]
    pub fn new(app: &AppIdentity) -> Self {
        Self { service: app.id }
    }

    /// The secret of `account`, if there is one.
    ///
    /// # Errors
    ///
    /// When the store cannot be reached or refuses (locked, denied).
    pub async fn get(&self, account: &str) -> Result<Option<String>, SecretsError> {
        imp::get(self.service, account).await
    }

    /// Stores (or replaces) the secret of `account`.
    ///
    /// # Errors
    ///
    /// When the store cannot be reached or refuses.
    pub async fn set(&self, account: &str, secret: &str) -> Result<(), SecretsError> {
        imp::set(self.service, account, secret).await
    }

    /// Deletes the secret of `account`; nothing to delete is not an error.
    ///
    /// # Errors
    ///
    /// When the store cannot be reached or refuses.
    pub async fn delete(&self, account: &str) -> Result<(), SecretsError> {
        imp::delete(self.service, account).await
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;

    use super::SecretsError;

    fn attributes<'a>(service: &'a str, account: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([("application", service), ("account", account)])
    }

    fn error(error: &oo7::Error) -> SecretsError {
        SecretsError(error.to_string())
    }

    /// The Secret Service, or the Secret portal inside a sandbox (oo7 picks).
    async fn keyring() -> Result<oo7::Keyring, SecretsError> {
        oo7::Keyring::new().await.map_err(|e| error(&e))
    }

    pub(super) async fn get(service: &str, account: &str) -> Result<Option<String>, SecretsError> {
        let keyring = keyring().await?;
        let items = keyring
            .search_items(&attributes(service, account))
            .await
            .map_err(|e| error(&e))?;
        let Some(item) = items.first() else {
            return Ok(None);
        };
        let secret = item.secret().await.map_err(|e| error(&e))?;
        std::str::from_utf8(secret.as_bytes())
            .ok()
            .map(|text| Some(text.to_owned()))
            .ok_or_else(|| SecretsError(format!("the secret of {account} is not text")))
    }

    pub(super) async fn set(service: &str, account: &str, secret: &str) -> Result<(), SecretsError> {
        let label = format!("{service}: {account}");
        keyring()
            .await?
            .create_item(&label, &attributes(service, account), oo7::Secret::text(secret), true)
            .await
            .map_err(|e| error(&e))
    }

    pub(super) async fn delete(service: &str, account: &str) -> Result<(), SecretsError> {
        keyring()
            .await?
            .delete(&attributes(service, account))
            .await
            .map_err(|e| error(&e))
    }
}

#[cfg(not(target_os = "linux"))]
#[allow(
    clippy::unused_async,
    reason = "the same signatures as the Linux store, which is async"
)]
mod imp {
    use super::SecretsError;

    fn entry(service: &str, account: &str) -> Result<keyring::Entry, SecretsError> {
        keyring::Entry::new(service, account).map_err(|e| SecretsError(e.to_string()))
    }

    pub(super) async fn get(service: &str, account: &str) -> Result<Option<String>, SecretsError> {
        match entry(service, account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretsError(e.to_string())),
        }
    }

    pub(super) async fn set(service: &str, account: &str, secret: &str) -> Result<(), SecretsError> {
        entry(service, account)?
            .set_password(secret)
            .map_err(|e| SecretsError(e.to_string()))
    }

    pub(super) async fn delete(service: &str, account: &str) -> Result<(), SecretsError> {
        match entry(service, account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretsError(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes to the real secret store of the machine running it, under a test account it deletes
    /// afterwards: run on demand (`cargo test -p gargouille-platform -- --ignored`), never in CI.
    #[tokio::test]
    #[ignore = "uses the system secret store"]
    async fn a_secret_round_trips_through_the_system_store() {
        let keychain = Keychain::new(&AppIdentity::GARGOUILLE);
        let account = "gargouille-test-round-trip";
        keychain.set(account, "s3cret").await.unwrap();
        assert_eq!(keychain.get(account).await.unwrap().as_deref(), Some("s3cret"));
        keychain.delete(account).await.unwrap();
        assert_eq!(keychain.get(account).await.unwrap(), None);
    }
}
