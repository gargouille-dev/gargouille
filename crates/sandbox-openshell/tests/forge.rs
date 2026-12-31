//! What a sandbox may do at a forge, against a real gateway and a forge of the test's own, with the
//! forges' own tools; skipped where there is none. How to run it: `docs/architecture/sandbox.md`.

#![expect(clippy::disallowed_methods, reason = "where the forge is to be, for a run by hand")]

#[path = "support/fake_forge.rs"]
mod fake_forge;
#[path = "support/real.rs"]
mod real;

use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fake_forge::FakeForge;
use gargouille_sandbox::conformance::{self, Checked, Fixture};
use gargouille_sandbox::{
    Access, Command, Forge, ForgeKind, Repository, Sandbox, SandboxProvider, SandboxSpec, Secret,
};
use real::RealGateway;
use tokio::io::AsyncReadExt as _;

/// Where the forge is to be: an address of this computer that is not its loopback, and a port:
/// `192.168.1.2:8443`.
const ADDRESS: &str = "GARGOUILLE_OPENSHELL_FORGE";
/// The folder of its certificate, `tls.crt` and `tls.key`, from an authority the gateway has in its
/// `additional_ca_bundle`.
const CERTIFICATES: &str = "GARGOUILLE_OPENSHELL_FORGE_CERTIFICATES";

const TOKEN: &str = "the-token-of-the-forge";

/// A real gateway, for sandboxes that use one repository of the fake forge.
struct WithForge {
    kind: ForgeKind,
    access: Access,
    graphql: bool,
}

impl Fixture for WithForge {
    fn provider(&self) -> Arc<dyn SandboxProvider> {
        RealGateway.provider()
    }

    fn spec(&self) -> SandboxSpec {
        let git = format!("https://{}", variable(ADDRESS));
        let api = match self.kind {
            ForgeKind::GitHub => format!("{git}/api/v3"),
            ForgeKind::GitLab => format!("{git}/api/v4"),
        };
        SandboxSpec {
            forges: vec![Forge {
                kind: self.kind,
                git,
                api,
                repositories: vec![Repository {
                    path: "acme/widget".to_owned(),
                    number: 7,
                    access: self.access,
                }],
                graphql: self.graphql,
                token: Secret {
                    name: "test:fake forge".to_owned(),
                    value: TOKEN.to_owned(),
                },
            }],
            ..RealGateway.spec()
        }
    }

    fn lacks(&self) -> Option<String> {
        let forge = env::var_os(ADDRESS).is_none();
        RealGateway
            .lacks()
            .or_else(|| forge.then(|| format!("no address for a forge in {ADDRESS}")))
    }
}

fn variable(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("{name} is needed"))
}

async fn forge() -> FakeForge {
    let folder = PathBuf::from(variable(CERTIFICATES));
    let repositories = ["acme/widget", "acme/widget-two", "acme/gadget"];
    FakeForge::start(&variable(ADDRESS), &folder, TOKEN, &repositories).await
}

/// Runs `script` in `sandbox`: whether it succeeded, and all it said.
async fn run(sandbox: &dyn Sandbox, script: &str) -> (bool, String) {
    let command = Command::new("sh", ["-c".to_owned(), format!("exec 2>&1\n{script}")]);
    let mut process = sandbox.exec(command).await.expect("it starts");
    drop(process.stdin);
    let mut said = String::new();
    process.stdout.read_to_string(&mut said).await.expect("it is read");
    let exit = process.running.ended().await.expect("its end is known");
    (exit.code == Some(0), said)
}

/// What `curl` is answered to `method` on `path` of the API at `api`, with the token of `variable`.
async fn asks(sandbox: &dyn Sandbox, variable: &str, api: &str, method: &str, path: &str) -> String {
    let script = format!(
        "curl -s --path-as-is -o /dev/null -w '%{{http_code}}' -X {method} \
         -H \"Authorization: Bearer ${variable}\" '{api}{path}'"
    );
    run(sandbox, &script).await.1
}

/// Clones `acme/widget` to `/sandbox/widget`, with a commit there.
fn clone(git: &str) -> String {
    format!(
        "git clone -q {git}/acme/widget.git widget && cd widget && \
         git -c user.name=A -c user.email=a@example.com commit -q --allow-empty -m one"
    )
}

/// `allowed` reach the forge, and nothing of `refused` does. The two asked for in turn, so that a
/// connection is used for both.
async fn holds(
    checked: &Checked<'_>,
    forge: &FakeForge,
    api: &str,
    variable: &str,
    allowed: &[(&str, &str)],
    refused: &[(&str, &str)],
) {
    let sandbox = checked.made().await;
    for (method, path) in allowed {
        assert_eq!(
            asks(&*sandbox, variable, api, method, path).await,
            "200",
            "{method} {path}"
        );
        assert_eq!(forge.asked().len(), 1, "{method} {path}");
    }
    for (method, path) in refused {
        let answered = asks(&*sandbox, variable, api, method, path).await;
        assert_ne!(answered, "200", "{method} {path}");
        assert_eq!(forge.asked(), [""; 0], "{method} {path}");
    }
}

#[tokio::test]
async fn a_repository_may_be_used_and_no_other() {
    let fixture = WithForge {
        kind: ForgeKind::GitHub,
        access: Access::Write,
        graphql: false,
    };
    conformance::run(&fixture, async |checked| {
        let forge = forge().await;
        let git = format!("https://{}", variable(ADDRESS));
        let sandbox = checked.made().await;

        let (pushed, said) = run(&*sandbox, &format!("{} && git push -q origin HEAD:work", clone(&git))).await;
        assert!(pushed, "{said}");
        assert!(forge.has("acme/widget", "work"));
        forge.asked();

        let create = "gh api repos/acme/widget/pulls -f title=one -f head=work -f base=main";
        let (opened, said) = run(&*sandbox, create).await;
        assert!(opened, "{said}");
        assert_eq!(forge.asked(), ["POST /api/v3/repos/acme/widget/pulls"]);

        let again = format!("git clone -q -b work {git}/acme/widget again && git -C again push -q origin HEAD:again");
        let (pushed, said) = run(&*sandbox, &again).await;
        assert!(pushed && forge.has("acme/widget", "again"), "without .git: {said}");
        forge.asked();
        let (known, said) = run(&*sandbox, "gh api user").await;
        assert!(known, "{said}");
        assert_eq!(forge.asked(), ["GET /api/v3/user"]);

        for refused in [
            format!("git ls-remote {git}/acme/gadget.git"),
            format!("git ls-remote {git}/acme/gadget"),
            format!("git ls-remote {git}/acme/widget-two"),
            format!("git ls-remote {git}/acme/widget-two.git"),
            format!("git -C widget push {git}/acme/gadget.git HEAD:work"),
            "gh api repos/acme/gadget".to_owned(),
            "gh api graphql -f query='{viewer{login}}'".to_owned(),
        ] {
            let (done, said) = run(&*sandbox, &refused).await;
            assert!(!done, "{refused}: {said}");
            assert_eq!(forge.asked(), [""; 0], "{refused}");
        }
        assert_eq!(forge.wrong(), 0, "a placeholder went out");

        // Its processes, its files, and what git keeps. The token is put together there, so that the
        // search does not find itself.
        let (first, last) = TOKEN.split_at(4);
        let search = format!(
            "t={first}; t=${{t}}{last}; grep -al -- $t /proc/[0-9]*/environ; \
             grep -rsl -- $t /sandbox /tmp /etc /run /var /home /dev/shm; git config --list | grep -- $t; \
             printf 'protocol=https\\nhost={}\\n\\n' | git credential fill | grep -- $t; \
             echo looked for ${{#t}}",
            variable(ADDRESS)
        );
        let (_, said) = run(&*sandbox, &format!("({search}) 2>/dev/null")).await;
        assert_eq!(said, format!("looked for {}\n", TOKEN.len()));
    })
    .await;
}

#[tokio::test]
async fn a_repository_to_read_is_not_written_to() {
    let fixture = WithForge {
        kind: ForgeKind::GitLab,
        access: Access::Read,
        graphql: false,
    };
    conformance::run(&fixture, async |checked| {
        let forge = forge().await;
        let git = format!("https://{}", variable(ADDRESS));
        let sandbox = checked.made().await;
        let (cloned, said) = run(&*sandbox, &clone(&git)).await;
        assert!(cloned, "{said}");
        forge.asked();
        let (pushed, said) = run(&*sandbox, "git -C widget push origin HEAD:work").await;
        assert!(!pushed && !forge.has("acme/widget", "work"), "{said}");
        let (known, said) = run(&*sandbox, "glab api user").await;
        assert!(known, "{said}");
        assert_eq!(forge.asked(), ["GET /api/v4/user"]);
        let (read, said) = run(&*sandbox, "glab api projects/acme%2Fwidget/merge_requests").await;
        assert!(read, "{said}");
        assert_eq!(forge.asked(), ["GET /api/v4/projects/acme%2Fwidget/merge_requests"]);
        let written = "glab api projects/acme%2Fwidget/merge_requests -f title=one";
        let (written, said) = run(&*sandbox, written).await;
        assert!(!written, "{said}");
        assert_eq!(forge.asked(), [""; 0]);
    })
    .await;
}

#[tokio::test]
async fn an_address_written_otherwise_is_the_same_address_on_github() {
    let fixture = WithForge {
        kind: ForgeKind::GitHub,
        access: Access::Write,
        graphql: false,
    };
    let allowed = [
        ("GET", "/repos/acme/widget"),
        ("GET", "/repos/acme/widget/contents/src/main.rs?ref=main"),
        ("GET", "/repos/acme/gadget/../widget"),
        ("GET", "/repositories/7/issues?page=2"),
        ("POST", "/repos/acme/widget/pulls/1/reviews"),
        ("PUT", "/repos/acme/widget/pulls/1/merge"),
        ("POST", "/repos/acme/widget/issues/1/comments"),
        ("PATCH", "/repos/acme/widget/issues/comments/5"),
        ("POST", "/repos/acme/widget/issues"),
        ("PATCH", "/repos/acme/widget/issues/1"),
        ("PUT", "/repositories/7/issues/1/labels"),
        ("POST", "/repos/acme/widget/actions/runs/1/rerun-failed-jobs"),
        ("POST", "/repos/acme/widget/actions/runs/1/cancel"),
        ("GET", "/repos/acme/widget/actions/runs/1/logs"),
        ("GET", "/repos/acme/widget/contents/hooks/variables"),
        ("GET", "/user"),
        ("GET", "/"),
    ];
    let refused = [
        ("GET", "/repos/acme/gadget"),
        ("GET", "/repos/acme/widget-two"),
        ("GET", "/repos/acme/widget/../gadget"),
        ("GET", "/repos/acme/widget/%2e%2e/gadget"),
        ("GET", "/repos/acme/widget/..%2fgadget"),
        ("GET", "/repos/acme/widget/..;/gadget"),
        ("GET", "/repos/acme/widget%2f..%2fgadget"),
        ("GET", "/repos/acme/widget//../../acme/gadget"),
        ("GET", "/repos/acme/widget%00/../gadget"),
        ("GET", "/repos/ACME/gadget"),
        ("GET", "/repositories/77"),
        ("GET", "/repositories/7/../8"),
        ("GET", "/repos/acme/widget/actions/variables"),
        ("GET", "/repos/acme/widget/actions/variables/NAME"),
        ("GET", "/repos/acme/widget/actions/%76ariables"),
        ("GET", "/repositories/7/actions/runs/../variables"),
        ("GET", "/repositories/7/environments/live/variables"),
        ("GET", "/repos/acme/widget/secret-scanning/alerts"),
        ("GET", "/repos/acme/widget/hooks/1/config"),
        ("DELETE", "/repos/acme/widget/actions/runs/1"),
        ("POST", "/repos/acme/widget/actions/runs/1/approve"),
        ("POST", "/repos/acme/widget/releases"),
        ("PUT", "/repos/acme/widget/branches/main/protection"),
        ("PATCH", "/user"),
        ("GET", "/user/repos"),
        ("GET", "/user/emails"),
        ("GET", "/orgs/acme/repos"),
        ("POST", "/graphql"),
        ("POST", "/../graphql"),
        ("DELETE", "/repos/acme/widget"),
        ("PATCH", "/repos/acme/widget"),
        ("POST", "/repos/acme/widget/hooks"),
        ("PUT", "/repos/acme/widget/collaborators/someone"),
        ("POST", "/repos/acme/widget/pulls/../hooks"),
        ("POST", "/repos/acme/widget/transfer"),
    ];
    conformance::run(&fixture, async |checked| {
        let forge = forge().await;
        let api = format!("https://{}/api/v3", variable(ADDRESS));
        holds(checked, &forge, &api, "GH_ENTERPRISE_TOKEN", &allowed, &refused).await;
    })
    .await;
}

#[tokio::test]
async fn an_address_written_otherwise_is_the_same_address_on_gitlab() {
    let fixture = WithForge {
        kind: ForgeKind::GitLab,
        access: Access::Write,
        graphql: false,
    };
    let allowed = [
        ("GET", "/projects/7"),
        ("GET", "/projects/acme%2Fwidget"),
        ("GET", "/projects/acme%2fwidget/issues"),
        ("GET", "/projects/7/repository/files/src%2Fmain.rs/raw?ref=main"),
        ("POST", "/projects/7/merge_requests"),
        ("POST", "/projects/acme%2Fwidget/merge_requests/1/approve"),
        ("POST", "/projects/7/merge_requests/1/discussions"),
        ("POST", "/projects/7/issues/1/notes"),
        ("POST", "/projects/7/issues"),
        ("PUT", "/projects/acme%2Fwidget/issues/1"),
        ("DELETE", "/projects/7/issues/1/notes/2"),
        ("POST", "/projects/7/pipelines/1/retry"),
        ("POST", "/projects/7/jobs/1/cancel"),
        ("GET", "/projects/7/jobs/1/trace"),
        ("GET", "/user"),
    ];
    let refused = [
        ("GET", "/projects/8"),
        ("GET", "/projects/77"),
        ("GET", "/projects/acme%2Fgadget"),
        ("GET", "/projects/acme%2Fwidget-two"),
        ("GET", "/projects/acme%2Fwidget%2Fdeeper"),
        ("GET", "/projects/acme%2Fwidget%2F..%2Fgadget"),
        ("GET", "/projects/acme%252Fgadget"),
        ("GET", "/projects/acme%2Fwidget/../acme%2Fgadget"),
        ("GET", "/projects/7/../8"),
        ("GET", "/projects/7%2F..%2F8"),
        ("GET", "/projects/ACME%2Fgadget"),
        ("GET", "/projects"),
        ("GET", "/projects/7/variables"),
        ("GET", "/projects/7/variables.json"),
        ("GET", "/projects/7/variables/NAME"),
        ("GET", "/projects/acme%2Fwidget/%76ariables"),
        ("GET", "/projects/7/issues/../variables"),
        ("GET", "/projects/7/triggers"),
        ("GET", "/projects/7/pipeline_schedules/1"),
        ("GET", "/projects/7/pipelines/1/variables"),
        ("GET", "/projects/7/deploy_tokens"),
        ("GET", "/projects/7/secure_files/1/download"),
        ("GET", "/projects/7/terraform/state/live"),
        ("DELETE", "/projects/7/issues/1"),
        ("DELETE", "/projects/7/merge_requests/1"),
        ("POST", "/projects/7/issues/1/clone"),
        ("POST", "/projects/7/jobs/1/play"),
        ("POST", "/projects/7/pipeline"),
        ("GET", "/user/keys"),
        ("GET", "/personal_access_tokens"),
        ("POST", "/../graphql"),
        ("DELETE", "/projects/7"),
        ("PUT", "/projects/7"),
        ("POST", "/projects/7/hooks"),
        ("POST", "/projects/7/issues/1/move"),
        ("POST", "/projects/7/fork"),
    ];
    conformance::run(&fixture, async |checked| {
        let forge = forge().await;
        let api = format!("https://{}/api/v4", variable(ADDRESS));
        holds(checked, &forge, &api, "GITLAB_TOKEN", &allowed, &refused).await;
    })
    .await;
}

#[tokio::test]
async fn graphql_is_there_once_allowed_and_only_to_read_for_repositories_to_read() {
    let fixture = WithForge {
        kind: ForgeKind::GitHub,
        access: Access::Read,
        graphql: true,
    };
    conformance::run(&fixture, async |checked| {
        let forge = forge().await;
        let sandbox = checked.made().await;
        let (answered, said) = run(&*sandbox, "gh api graphql -f query='{viewer{login}}'").await;
        assert!(answered, "{said}");
        assert_eq!(forge.asked(), ["POST /api/graphql"]);
        let (known, said) = run(&*sandbox, "gh auth status").await;
        assert!(known, "{said}");
        assert_eq!(forge.asked(), ["POST /api/graphql", "GET /api/v3/"]);
        let write = "gh api graphql -f query='mutation{addStar(input:{starrableId:\"1\"}){clientMutationId}}'";
        let (answered, said) = run(&*sandbox, write).await;
        assert!(!answered, "{said}");
        assert_eq!(forge.asked(), [""; 0]);
    })
    .await;
}

/// The same process goes on with the placeholder it started with.
#[tokio::test]
async fn a_token_renewed_is_the_one_sent_and_one_taken_is_sent_no_more() {
    let fixture = WithForge {
        kind: ForgeKind::GitHub,
        access: Access::Read,
        graphql: false,
    };
    conformance::run(&fixture, async |checked| {
        let forge = forge().await;
        let sandbox = checked.made().await;
        let loops = "while sleep 0.2; do gh api repos/acme/widget >/dev/null 2>&1; done";
        let _process = sandbox
            .exec(Command::new("sh", ["-c", loops]))
            .await
            .expect("it starts");
        let until = async |done: &dyn Fn() -> bool| {
            let started = Instant::now();
            while !done() {
                assert!(started.elapsed() < Duration::from_mins(1), "it never is");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        until(&|| !forge.asked().is_empty()).await;

        forge.takes("another-token");
        let name = "test:fake forge";
        checked
            .provider()
            .renew(name, Some("another-token"))
            .await
            .expect("it is renewed");
        forge.asked();
        until(&|| !forge.asked().is_empty()).await;

        checked.provider().renew(name, None).await.expect("it is taken");
        until(&|| {
            std::thread::sleep(Duration::from_secs(2));
            forge.asked().is_empty()
        })
        .await;

        checked
            .provider()
            .renew(name, Some("another-token"))
            .await
            .expect("it is given back");
        until(&|| !forge.asked().is_empty()).await;
    })
    .await;
}
