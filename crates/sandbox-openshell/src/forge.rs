//! A [`Forge`] in OpenShell's terms: a profile and a provider of its own for each sandbox. The
//! profile says which requests may be made, and that the token goes with these alone; the provider
//! holds the token. In the sandbox is only a placeholder, which OpenShell swaps on the way.
//!
//! **What is allowed is written here whole**: a request no rule names is refused, 403. OpenShell
//! reads a request's address before it matches it: `..`, `//` and needless encodings are resolved
//! first, or refused, and what it sends on is what it matched. Capitals count, though forges ignore
//! them: a path in others is refused.
//!
//! **What it can't see is a request's body**, so nor another repository named there
//! (`docs/architecture/sandbox.md`).

use std::collections::{BTreeSet, HashMap};

use gargouille_sandbox::{Access, Error, Forge, ForgeKind, Repository, Result};
use tonic::transport::Uri;

use crate::policy::ADDRESSES;
use crate::protocol::openshell::datamodel::v1::Provider;
use crate::protocol::openshell::sandbox::v1::{
    L7Allow, L7DenyRule, L7QueryMatcher, L7Rule, NetworkAccessPreset, NetworkBinary, NetworkEndpoint,
    NetworkEnforcementMode,
};
use crate::protocol::openshell::v1::{ProviderProfile, ProviderProfileCredential};

/// How a forge's tools find what they sign in with.
struct Tools {
    /// The forge's name here: its profile's ends with it.
    name: &'static str,
    /// Where they look for a token, git's helper too.
    token: &'static str,
    /// Where they look for the host to talk to; `None` when it is the one they talk to anyway.
    host: Option<&'static str>,
    /// The user name git gives with a token.
    username: &'static str,
}

fn tools(forge: &Forge, git: &Place) -> Tools {
    match forge.kind {
        // As `gh help environment` says: these two share a variable, any other server has its own.
        ForgeKind::GitHub if git.host == "github.com" || git.host.ends_with(".ghe.com") => Tools {
            name: "github",
            token: "GH_TOKEN",
            host: (git.host != "github.com").then_some("GH_HOST"),
            username: "x-access-token",
        },
        ForgeKind::GitHub => Tools {
            name: "github-enterprise",
            token: "GH_ENTERPRISE_TOKEN",
            host: Some("GH_HOST"),
            username: "x-access-token",
        },
        ForgeKind::GitLab => Tools {
            name: "gitlab",
            token: "GITLAB_TOKEN",
            host: Some("GITLAB_HOST"),
            username: "oauth2",
        },
    }
}

/// A base URL taken apart.
struct Place {
    host: String,
    port: u32,
    /// Its path, without a `/` at its end.
    path: String,
}

impl Place {
    fn new(url: &str) -> Result<Self> {
        let refused = || Error::Failed(format!("{url} is no https:// address: a token is sent to no other"));
        let uri: Uri = url.parse().map_err(|_| refused())?;
        if uri.scheme_str() != Some("https") {
            return Err(refused());
        }
        Ok(Self {
            host: uri.host().ok_or_else(refused)?.to_ascii_lowercase(),
            port: uri.port_u16().unwrap_or(443).into(),
            path: uri.path().trim_end_matches('/').to_owned(),
        })
    }

    /// The host, and its port unless it is the usual one.
    fn authority(&self) -> String {
        match self.port {
            443 => self.host.clone(),
            port => format!("{}:{port}", self.host),
        }
    }

    /// What `path` here answers to who reads it, and nothing under it.
    fn at(&self, path: String) -> NetworkEndpoint {
        NetworkEndpoint {
            path: path.clone(),
            ..self.under("", vec![allow("GET", path)])
        }
    }

    /// All that is under `path` here, where only what `rules` allow is.
    fn under(&self, path: &str, rules: Vec<L7Allow>) -> NetworkEndpoint {
        NetworkEndpoint {
            path: format!("{path}/**"),
            protocol: "rest".to_owned(),
            rules: rules.into_iter().map(|allow| L7Rule { allow: Some(allow) }).collect(),
            ..self.endpoint()
        }
    }

    fn endpoint(&self) -> NetworkEndpoint {
        NetworkEndpoint {
            host: self.host.clone(),
            ports: vec![self.port],
            // Otherwise what breaks the rules is logged, and let through.
            enforcement: NetworkEnforcementMode::Enforce.into(),
            // The same as the open network's (`policy::open`): OpenShell refuses rules that differ on it.
            allowed_ips: ADDRESSES.map(str::to_owned).to_vec(),
            ..NetworkEndpoint::default()
        }
    }
}

/// What the gateway is to be given for one forge of a sandbox.
pub(crate) struct Bundle {
    /// Of both, at the gateway.
    pub(crate) profile: ProviderProfile,
    /// The variable of the token.
    pub(crate) variable: &'static str,
    /// What else the sandbox's programs are told, by variables of these names.
    environment: Vec<(&'static str, String)>,
    /// git's settings.
    settings: Vec<(String, String)>,
}

/// What the gateway is to be given for `forges`, used by sandbox `sandbox`.
pub(crate) fn bundles(sandbox: &str, forges: &[Forge]) -> Result<Vec<Bundle>> {
    let bundles: Vec<Bundle> = forges
        .iter()
        .map(|forge| bundle(sandbox, forge))
        .collect::<Result<_>>()?;
    let variables: BTreeSet<_> = bundles.iter().map(|bundle| bundle.variable).collect();
    if variables.len() < bundles.len() {
        return Err(Error::Unsupported("use two forges whose tools share a variable"));
    }
    Ok(bundles)
}

fn bundle(sandbox: &str, forge: &Forge) -> Result<Bundle> {
    let (git, api) = (Place::new(&forge.git)?, Place::new(&forge.api)?);
    let tools = tools(forge, &git);
    let mut endpoints = Vec::new();
    for repository in &forge.repositories {
        check(repository)?;
        endpoints.extend(over_git(&git, repository));
        endpoints.extend(over_api(forge.kind, &api, repository));
    }
    // Whose token it is: what `gh api user` and `glab api user` ask, and an agent with them.
    endpoints.push(api.at(format!("{}/user", api.path)));
    // What `gh auth status` reads the token's scopes from: the API's list of its own addresses.
    endpoints.push(api.at(format!("{}/", api.path)));
    if forge.graphql {
        endpoints.push(over_graphql(forge, &api));
    }
    let mut environment: Vec<_> = tools.host.map(|name| (name, git.authority())).into_iter().collect();
    if forge.kind == ForgeKind::GitLab {
        // The token goes in `Authorization`, as git's does: `glab` has a header of its own, where
        // GitLab takes no OAuth token.
        environment.push(("GLAB_IS_OAUTH2", "true".to_owned()));
    }
    Ok(Bundle {
        profile: ProviderProfile {
            id: format!("{}{}", prefix(sandbox), tools.name),
            display_name: format!("{} of {sandbox}", git.host),
            description: "Made by Gargouille for one sandbox, and removed with it.".to_owned(),
            credentials: vec![ProviderProfileCredential {
                name: "token".to_owned(),
                env_vars: vec![tools.token.to_owned()],
                // It may be taken away.
                required: false,
                auth_style: "bearer".to_owned(),
                header_name: "authorization".to_owned(),
                // What runs goes on when the token is renewed.
                stable_placeholder: true,
                ..ProviderProfileCredential::default()
            }],
            endpoints,
            binaries: vec![NetworkBinary { path: "/**".to_owned() }],
            ..ProviderProfile::default()
        },
        variable: tools.token,
        environment,
        settings: vec![(
            format!("credential.{}.helper", forge.git.trim_end_matches('/')),
            format!(
                "!f() {{ test \"$1\" = get && echo username={} && echo \"password=${}\"; }}; f",
                tools.username, tools.token
            ),
        )],
    })
}

/// What the names of all that is made for `sandbox` begin with.
pub(crate) fn prefix(sandbox: &str) -> String {
    format!("{sandbox}-")
}

/// The variables of a sandbox given `bundles`. git takes its settings from them, so that no file of
/// the image or of the user's is written.
pub(crate) fn environment(bundles: &[Bundle]) -> HashMap<String, String> {
    let mut variables: HashMap<String, String> = HashMap::new();
    let mut count = 0;
    for bundle in bundles {
        for (name, value) in &bundle.environment {
            variables.insert((*name).to_owned(), value.clone());
        }
        for (key, value) in &bundle.settings {
            variables.insert(format!("GIT_CONFIG_KEY_{count}"), key.clone());
            variables.insert(format!("GIT_CONFIG_VALUE_{count}"), value.clone());
            count += 1;
        }
    }
    if count > 0 {
        variables.insert("GIT_CONFIG_COUNT".to_owned(), count.to_string());
    }
    variables
}

/// A path is part of a rule, where `*` or `..` would mean another repository.
fn check(repository: &Repository) -> Result<()> {
    let is_name = |name: &str| {
        !matches!(name, "" | "." | "..")
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    };
    if repository.path.contains('/') && repository.path.split('/').all(is_name) {
        return Ok(());
    }
    Err(Error::Failed(format!("{:?} is no repository's path", repository.path)))
}

fn allow(method: &str, path: String) -> L7Allow {
    L7Allow {
        method: method.to_owned(),
        path,
        ..L7Allow::default()
    }
}

/// The requests of git's protocol over HTTP, and no other page of the repository. Its address is
/// written with `.git` or without.
fn over_git(git: &Place, repository: &Repository) -> [NetworkEndpoint; 2] {
    let services = match repository.access {
        Access::Read => &["git-upload-pack"][..],
        Access::Write => &["git-upload-pack", "git-receive-pack"],
    };
    [".git", ""].map(|end| {
        let root = format!("{}/{}{end}", git.path, repository.path);
        let any = services.iter().map(|&service| service.to_owned()).collect();
        let refs = L7Allow {
            query: HashMap::from([(
                "service".to_owned(),
                L7QueryMatcher {
                    any,
                    ..L7QueryMatcher::default()
                },
            )]),
            ..allow("GET", format!("{root}/info/refs"))
        };
        let exchanges = services
            .iter()
            .map(|service| allow("POST", format!("{root}/{service}")));
        git.under(&root, [refs].into_iter().chain(exchanges).collect())
    })
}

/// A repository's part of a REST API, each path under the repository's own.
struct Api {
    /// What may be written to, by method: pull or merge requests and issues, their reviews and
    /// comments, and the checks run again or cancelled.
    written: &'static [(&'static str, &'static str)],
    /// What may not be, though it is among these.
    kept: &'static [(&'static str, &'static str)],
    /// What shows secrets, or is likely to: read by nobody, whatever the token may.
    secret: &'static [&'static str],
}

const GITHUB: Api = Api {
    // A pull request is an issue too: its comments and its labels are the issue's.
    written: &[
        ("*", "pulls"),
        ("*", "pulls/**"),
        ("*", "issues"),
        ("*", "issues/**"),
        ("POST", "actions/runs/*/rerun"),
        ("POST", "actions/runs/*/rerun-failed-jobs"),
        ("POST", "actions/runs/*/cancel"),
        ("POST", "actions/runs/*/force-cancel"),
        ("POST", "actions/jobs/*/rerun"),
    ],
    kept: &[],
    // Of a secret the API gives the name only, but of a variable its value, of an alert of secret
    // scanning the secret found, and of a webhook its address, often one.
    secret: &[
        "actions/organization-secrets",
        "actions/organization-variables",
        "actions/secrets",
        "actions/variables",
        "agents/organization-secrets",
        "agents/organization-variables",
        "agents/secrets",
        "agents/variables",
        "codespaces/secrets",
        "dependabot/secrets",
        "environments/*/secrets",
        "environments/*/variables",
        "hooks",
        "secret-scanning",
    ],
};

const GITLAB: Api = Api {
    written: &[
        ("*", "merge_requests"),
        ("*", "merge_requests/**"),
        ("*", "issues"),
        ("*", "issues/**"),
        ("POST", "pipelines/*/retry"),
        ("POST", "pipelines/*/cancel"),
        ("POST", "jobs/*/retry"),
        ("POST", "jobs/*/cancel"),
    ],
    // Deleted, they are for good; moved or cloned, an issue goes to another project.
    kept: &[
        ("DELETE", "merge_requests/*"),
        ("DELETE", "issues/*"),
        ("*", "issues/*/clone*"),
        ("*", "issues/*/move*"),
    ],
    secret: &[
        "access_tokens",
        "deploy_tokens",
        "hooks",
        "integrations",
        "pipeline_schedules",
        "pipelines/*/variables",
        "secure_files",
        "services",
        "terraform",
        "triggers",
        "variables",
    ],
};

/// The repository's part of the REST API, by its path and by its number.
fn over_api(kind: ForgeKind, api: &Place, repository: &Repository) -> [NetworkEndpoint; 2] {
    let (path, number) = (&repository.path, repository.number);
    let (roots, part) = match kind {
        // `gh api --paginate` follows links to `/repositories/<number>`.
        ForgeKind::GitHub => ([format!("repos/{path}"), format!("repositories/{number}")], GITHUB),
        ForgeKind::GitLab => (
            [
                format!("projects/{}", path.replace('/', "%2F")),
                format!("projects/{number}"),
            ],
            GITLAB,
        ),
    };
    roots.map(|root| {
        let root = format!("{}/{root}", api.path);
        let mut rules = vec![allow("GET", root.clone()), allow("GET", format!("{root}/**"))];
        if repository.access == Access::Write {
            let written = part.written.iter();
            rules.extend(written.map(|(method, path)| allow(method, format!("{root}/{path}"))));
        }
        let kept = part
            .kept
            .iter()
            .map(|&(method, path)| (method, format!("{root}/{path}")));
        // GitLab answers to `variables.json` as to `variables`.
        let secret = part
            .secret
            .iter()
            .flat_map(|path| ["*", "*/**"].map(|end| ("*", format!("{root}/{path}{end}"))));
        NetworkEndpoint {
            // They win over what is allowed.
            deny_rules: kept
                .chain(secret)
                .map(|(method, path)| L7DenyRule {
                    method: method.to_owned(),
                    path,
                    ..L7DenyRule::default()
                })
                .collect(),
            // GitLab's way to write a path, a project's or a file's, as one part of an address.
            allow_encoded_slash: kind == ForgeKind::GitLab,
            ..api.under(&root, rules)
        }
    })
}

/// The GraphQL API, for every repository of the token: to read, unless one may be written to.
fn over_graphql(forge: &Forge, api: &Place) -> NetworkEndpoint {
    // Beside the version of the REST one, where that has one.
    let version = match forge.kind {
        ForgeKind::GitHub => "/v3",
        ForgeKind::GitLab => "/v4",
    };
    let beside = api.path.strip_suffix(version).unwrap_or(&api.path);
    let writes = forge.repositories.iter().any(|it| it.access == Access::Write);
    let access = if writes {
        NetworkAccessPreset::ReadWrite
    } else {
        NetworkAccessPreset::ReadOnly
    };
    NetworkEndpoint {
        path: format!("{beside}/graphql"),
        protocol: "graphql".to_owned(),
        access: access.into(),
        ..api.endpoint()
    }
}

impl std::fmt::Debug for Provider {
    /// Without the tokens it holds.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provider")
            .field("metadata", &self.metadata)
            .field("type", &self.r#type)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use gargouille_sandbox::Secret;

    use super::*;
    use crate::protocol::openshell::sandbox::v1::NetworkTlsMode;

    fn forge(kind: ForgeKind, git: &str, api: &str, repositories: &[(&str, u64, Access)]) -> Forge {
        Forge {
            kind,
            git: git.to_owned(),
            api: api.to_owned(),
            repositories: repositories
                .iter()
                .map(|&(path, number, access)| Repository {
                    path: path.to_owned(),
                    number,
                    access,
                })
                .collect(),
            graphql: false,
            token: Secret {
                name: "forge".to_owned(),
                value: "hidden".to_owned(),
            },
        }
    }

    fn github(repositories: &[(&str, u64, Access)]) -> Forge {
        forge(
            ForgeKind::GitHub,
            "https://github.com",
            "https://api.github.com",
            repositories,
        )
    }

    fn gitlab(repositories: &[(&str, u64, Access)]) -> Forge {
        forge(
            ForgeKind::GitLab,
            "https://gitlab.example.com:8443/",
            "https://gitlab.example.com:8443/api/v4",
            repositories,
        )
    }

    /// What `forge` allows, a line each: `api.github.com:443 GET /repos/acme/widget`.
    fn allowed(forge: &Forge) -> Vec<String> {
        let bundle = bundle("garg-1", forge).expect("it is one");
        let mut lines = Vec::new();
        for endpoint in bundle.profile.endpoints {
            assert_eq!(endpoint.enforcement(), NetworkEnforcementMode::Enforce, "only logged");
            assert_eq!(endpoint.tls(), NetworkTlsMode::Unspecified, "not read");
            assert_eq!(endpoint.protocol, "rest");
            let at = format!("{}:{}", endpoint.host, endpoint.ports[0]);
            let under = endpoint.path.trim_end_matches("/**");
            // Those not of a repository, of every sandbox.
            if endpoint.path.ends_with("/user") || endpoint.path.ends_with('/') {
                continue;
            }
            for rule in endpoint.rules {
                let allow = rule.allow.expect("it allows");
                assert!(allow.path.starts_with(under), "{} is not under {under}", allow.path);
                let query: Vec<_> = allow
                    .query
                    .iter()
                    .map(|(name, it)| format!("?{name}={}", it.any.join("|")))
                    .collect();
                lines.push(format!("{at} {} {}{}", allow.method, allow.path, query.concat()));
            }
        }
        lines
    }

    #[test]
    fn a_repository_to_read_is_cloned_and_read() {
        assert_eq!(
            allowed(&github(&[("acme/widget", 7, Access::Read)])),
            [
                "github.com:443 GET /acme/widget.git/info/refs?service=git-upload-pack",
                "github.com:443 POST /acme/widget.git/git-upload-pack",
                "github.com:443 GET /acme/widget/info/refs?service=git-upload-pack",
                "github.com:443 POST /acme/widget/git-upload-pack",
                "api.github.com:443 GET /repos/acme/widget",
                "api.github.com:443 GET /repos/acme/widget/**",
                "api.github.com:443 GET /repositories/7",
                "api.github.com:443 GET /repositories/7/**",
            ]
        );
        assert_eq!(
            allowed(&gitlab(&[("group/sub/project", 7, Access::Read)])),
            [
                "gitlab.example.com:8443 GET /group/sub/project.git/info/refs?service=git-upload-pack",
                "gitlab.example.com:8443 POST /group/sub/project.git/git-upload-pack",
                "gitlab.example.com:8443 GET /group/sub/project/info/refs?service=git-upload-pack",
                "gitlab.example.com:8443 POST /group/sub/project/git-upload-pack",
                "gitlab.example.com:8443 GET /api/v4/projects/group%2Fsub%2Fproject",
                "gitlab.example.com:8443 GET /api/v4/projects/group%2Fsub%2Fproject/**",
                "gitlab.example.com:8443 GET /api/v4/projects/7",
                "gitlab.example.com:8443 GET /api/v4/projects/7/**",
            ]
        );
    }

    /// Beside one to read, which gains nothing.
    #[test]
    fn a_repository_to_write_is_pushed_to_and_its_requests_worked_on() {
        let more = |forge: fn(&[(&str, u64, Access)]) -> Forge| {
            let read = allowed(&forge(&[
                ("acme/widget", 7, Access::Read),
                ("acme/gadget", 8, Access::Read),
            ]));
            let write = allowed(&forge(&[
                ("acme/widget", 7, Access::Write),
                ("acme/gadget", 8, Access::Read),
            ]));
            write
                .into_iter()
                .filter(|line| !read.contains(line))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            more(github),
            [
                "github.com:443 GET /acme/widget.git/info/refs?service=git-upload-pack|git-receive-pack",
                "github.com:443 POST /acme/widget.git/git-receive-pack",
                "github.com:443 GET /acme/widget/info/refs?service=git-upload-pack|git-receive-pack",
                "github.com:443 POST /acme/widget/git-receive-pack",
            ]
            .into_iter()
            .map(str::to_owned)
            .chain(["repos/acme/widget", "repositories/7"].into_iter().flat_map(|root| {
                let lines = GITHUB.written.iter();
                lines.map(move |(method, path)| format!("api.github.com:443 {method} /{root}/{path}"))
            }))
            .collect::<Vec<_>>()
        );
        let gitlab = more(gitlab);
        assert!(
            gitlab
                .iter()
                .all(|line| line.contains("widget") || line.contains("/projects/7/")),
            "{gitlab:?}"
        );
        assert_eq!(gitlab.len(), 4 + 2 * GITLAB.written.len());
    }

    /// Whatever the repository may be used for, and by each of its addresses.
    #[test]
    fn what_shows_secrets_is_denied() {
        for access in [Access::Read, Access::Write] {
            for (forge, path) in [
                (github(&[("acme/widget", 7, access)]), "/environments/*/variables"),
                (gitlab(&[("acme/widget", 7, access)]), "/pipelines/*/variables"),
            ] {
                let endpoints = bundle("garg-1", &forge).expect("it is one").profile.endpoints;
                let denied = |end: &str| {
                    let denied = endpoints.iter().flat_map(|endpoint| &endpoint.deny_rules);
                    denied
                        .filter(|rule| rule.method == "*" && rule.path.ends_with(end))
                        .count()
                };
                for end in ["*", "*/**"] {
                    assert_eq!(denied(&format!("{path}{end}")), 2, "{path}{end}");
                }
            }
        }
    }

    #[test]
    fn who_the_token_is_may_be_asked_and_nothing_under_it() {
        for (forge, paths) in [
            (github(&[]), ["/user", "/"]),
            (gitlab(&[]), ["/api/v4/user", "/api/v4/"]),
        ] {
            let endpoints = bundle("garg-1", &forge).expect("it is one").profile.endpoints;
            let found: Vec<_> = endpoints.iter().map(|endpoint| endpoint.path.as_str()).collect();
            assert_eq!(found, paths);
            for endpoint in &endpoints {
                let allowed = endpoint.rules[0].allow.as_ref().expect("it allows");
                assert_eq!((allowed.method.as_str(), &allowed.path), ("GET", &endpoint.path));
                assert_eq!(endpoint.rules.len(), 1);
            }
        }
    }

    #[test]
    fn graphql_is_there_when_allowed_beside_the_rest_api() {
        for (api, path) in [
            ("https://api.github.com", "/graphql"),
            ("https://github.example.com/api/v3", "/api/graphql"),
        ] {
            for (access, preset) in [
                (Access::Read, NetworkAccessPreset::ReadOnly),
                (Access::Write, NetworkAccessPreset::ReadWrite),
            ] {
                let forge = Forge {
                    api: api.to_owned(),
                    graphql: true,
                    ..github(&[("acme/widget", 7, access)])
                };
                let endpoints = bundle("garg-1", &forge).expect("it is one").profile.endpoints;
                let last = &endpoints[endpoints.len() - 1];
                assert_eq!(
                    (last.protocol.as_str(), last.path.as_str(), last.access()),
                    ("graphql", path, preset)
                );
                assert_eq!(last.enforcement(), NetworkEnforcementMode::Enforce);
            }
        }
    }

    #[test]
    fn what_would_mean_more_than_a_repository_is_refused() {
        for path in [
            "acme",
            "acme/*",
            "acme/**",
            "acme/..",
            "acme//widget",
            "/widget",
            "acme/wid?et",
            "acme/[a]",
            "acme/a%2Fb",
        ] {
            assert!(bundle("garg-1", &github(&[(path, 7, Access::Read)])).is_err(), "{path}");
        }
        for url in ["http://github.com", "github.com", ""] {
            let forge = Forge {
                git: url.to_owned(),
                ..github(&[])
            };
            assert!(bundle("garg-1", &forge).is_err(), "{url}");
        }
        assert!(
            bundles("garg-1", &[github(&[]), github(&[])]).is_err(),
            "one token would hide the other"
        );
    }

    #[test]
    fn each_tool_finds_the_placeholder_where_it_looks_and_the_host() {
        let enterprise = forge(
            ForgeKind::GitHub,
            "https://github.example.com",
            "https://github.example.com/api/v3",
            &[],
        );
        let bundles = bundles("garg-1", &[github(&[]), enterprise, gitlab(&[])]).expect("they are three");
        let tokens: Vec<_> = bundles
            .iter()
            .map(|bundle| (bundle.profile.id.as_str(), bundle.variable))
            .collect();
        assert_eq!(
            tokens,
            [
                ("garg-1-github", "GH_TOKEN"),
                ("garg-1-github-enterprise", "GH_ENTERPRISE_TOKEN"),
                ("garg-1-gitlab", "GITLAB_TOKEN"),
            ]
        );
        let variables = environment(&bundles);
        for (name, value) in [
            ("GH_HOST", "github.example.com"),
            ("GITLAB_HOST", "gitlab.example.com:8443"),
            ("GLAB_IS_OAUTH2", "true"),
            ("GIT_CONFIG_COUNT", "3"),
            ("GIT_CONFIG_KEY_0", "credential.https://github.com.helper"),
            ("GIT_CONFIG_KEY_2", "credential.https://gitlab.example.com:8443.helper"),
        ] {
            assert_eq!(variables.get(name).map(String::as_str), Some(value), "{name}");
        }
        assert!(variables["GIT_CONFIG_VALUE_2"].contains("username=oauth2 && echo \"password=$GITLAB_TOKEN\""));
        assert!(environment(&[]).is_empty());
    }

    #[test]
    fn a_token_is_not_printed() {
        let kept = Provider {
            credentials: [("GH_TOKEN".to_owned(), "hidden".to_owned())].into(),
            ..Provider::default()
        };
        assert!(
            !format!("{kept:?} {:?}", github(&[])).contains("hidden"),
            "a token is printed"
        );
    }
}
