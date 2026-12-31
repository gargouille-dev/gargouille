//! The repositories a sandbox may use, and the token it uses them with: what the engine means, each
//! provider translating it into its own rules.

/// A forge, reached for some of its repositories only.
///
/// In the sandbox, `git`, and `gh` or `glab`, find a placeholder where they look for a token. The
/// provider puts the token in its place, on the requests to `repositories` alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forge {
    /// Which one, as its API is told by it.
    pub kind: ForgeKind,
    /// Where git finds its repositories: `https://github.com`.
    pub git: String,
    /// Where its REST API is: `https://api.github.com`, `https://gitlab.example.com/api/v4`.
    pub api: String,
    /// Those that may be used. No other is.
    pub repositories: Vec<Repository>,
    /// Whether its GraphQL API may be used. No provider can tell which repository a query is about:
    /// allowed, it reaches **every** repository the token does.
    pub graphql: bool,
    /// What signs in there.
    pub token: Secret,
}

/// The forges a sandbox can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgeKind {
    /// github.com, GitHub Enterprise.
    GitHub,
    /// gitlab.com, or one of one's own.
    GitLab,
}

/// A repository a sandbox may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// Its path, as the forge writes it, capitals too: `acme/widget`, `group/sub/project`.
    pub path: String,
    /// Its number at the forge, whose API answers with links by it.
    pub number: u64,
    /// What may be done with it.
    pub access: Access,
}

/// What a sandbox may do with a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Clone it, fetch from it, and read it through the API, but for its secrets.
    Read,
    /// Also push to it, work on its pull or merge requests (merging them too) and on its issues, and
    /// run its checks again or cancel them. Not administer it.
    Write,
}

/// Something secret, under the name the engine keeps it by. Its value is never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret {
    /// The engine's name for it, no secret: what [`renew`](crate::SandboxProvider::renew) finds it
    /// by.
    pub name: String,
    /// Its value.
    pub value: String,
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secret")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}
