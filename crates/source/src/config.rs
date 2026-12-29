use serde::Deserialize;

/// A connection, as `sources.toml` declares it: one account on one host.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ConnectionConfig {
    /// Its id: names its tokens in the keyring and appears in feeds.
    pub id: String,
    /// Its source kind: `github`, `gitlab`, `jira`.
    pub kind: String,
    /// Its base URL: `https://github.com`, `https://gitlab.acme.com`.
    pub url: String,
    /// How it authenticates.
    #[serde(default)]
    pub auth: Auth,
    /// The default views of its kind the user hid ([`crate::DefaultView::id`]): not shown, not
    /// read.
    #[serde(default)]
    pub hidden_views: Vec<String>,
    /// What only its kind reads (a Jira email, an API path).
    #[serde(flatten)]
    pub options: serde_json::Map<String, serde_json::Value>,
}

impl ConnectionConfig {
    /// Whether it connects to the same place, the same way, as `other`: what one's token is and may
    /// do holds for the other. The default views hidden are the feeds' matter.
    #[must_use]
    pub fn connects_as(&self, other: &Self) -> bool {
        // Each field named: a new one is to be thought of.
        let Self {
            id,
            kind,
            url,
            auth,
            hidden_views: _,
            options,
        } = self;
        (id, kind, url, auth, options) == (&other.id, &other.kind, &other.url, &other.auth, &other.options)
    }
}

/// How a connection authenticates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    /// A token from the keyring.
    #[default]
    Token,
    /// None: public data only (a public Jira project). There is no write token.
    None,
}

/// A feed, as `sources.toml` declares it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FeedConfig {
    /// Its id.
    pub id: String,
    /// The connection that reads it.
    pub connection: String,
    /// Its kind: `notifications`, `project`, `jql`…
    pub kind: String,
    /// The name the user gave it.
    pub name: Option<String>,
    /// What only its kind reads (a project number, a query).
    #[serde(flatten)]
    pub options: serde_json::Map<String, serde_json::Value>,
}

/// Which token a request needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenUse {
    /// Reading: sync, details, lookups.
    Read,
    /// Writing: only actions a click (or an explicit command) asked for.
    Write,
}

/// Where tokens come from: the keyring, a fake in tests.
pub trait Secrets: Send + Sync {
    /// The token of `connection` for `usage`. The write token falls back to the read one.
    fn token(&self, connection: &str, usage: TokenUse) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_specific_settings_stay_with_the_connection() {
        let connection: ConnectionConfig = serde_json::from_value(serde_json::json!({
            "id": "openshift-jira",
            "kind": "jira",
            "url": "https://issues.redhat.com",
            "auth": "none",
            "email": "me@example.com"
        }))
        .unwrap();
        assert_eq!(connection.auth, Auth::None);
        assert_eq!(connection.options["email"], "me@example.com");
    }

    #[test]
    fn connections_use_a_token_unless_told_otherwise() {
        let connection: ConnectionConfig =
            serde_json::from_value(serde_json::json!({"id": "github", "kind": "github", "url": "https://github.com"}))
                .unwrap();
        assert_eq!(connection.auth, Auth::Token);
    }
}
