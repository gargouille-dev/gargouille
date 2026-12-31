//! A sandbox's life at a gateway.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use futures::future::BoxFuture;
use gargouille_sandbox::{Capabilities, Error, Labels, Result, Sandbox, SandboxId, SandboxProvider, SandboxSpec};
use prost_types::value::Kind;
use prost_types::{Struct, Value};
use tonic::{Code, Status};

use crate::GatewayOptions;
use crate::forge::{self, Bundle};
use crate::gateway::Gateway;
use crate::policy::{open, policy};
use crate::protocol::openshell::datamodel::v1::{WorkspaceSelector, workspace_selector};
use crate::protocol::openshell::v1::sandbox_stream_event::Payload;
use crate::protocol::openshell::v1::{
    self as api, CreateSandboxRequest, DeleteSandboxRequest, GetSandboxRequest, ListSandboxesRequest, SandboxPhase,
    SandboxTemplate, StartSandboxRequest, StopSandboxRequest, WatchSandboxRequest,
};
use crate::sandbox::OpenShellSandbox;

/// On every sandbox made here, so that none of the user's own, at the same gateway, is ever listed.
pub(crate) const OURS: (&str, &str) = ("made-by", "gargouille");

/// What a sandbox lives as long as: what a session runs comes beside. Alone, `sleep` would not end
/// when asked, being the first of its processes, and the gateway waits two seconds before it kills.
const IDLE: [&str; 3] = ["/bin/sh", "-c", "trap 'exit 0' TERM; sleep infinity & wait"];

/// A gateway, and what its sandboxes are made of.
#[derive(Debug, Clone)]
pub struct OpenShellOptions {
    /// How it is reached.
    pub gateway: GatewayOptions,
    /// The gateway's workspace the sandboxes are in: `default` unless its administrator made others.
    pub workspace: String,
    /// What a sandbox may be made from, by name ([`SandboxSpec::template`]).
    pub templates: BTreeMap<String, Template>,
    /// The names of one or two labels (`pypi.org`) a sandbox reaches: OpenShell opens those of three
    /// or more all at once, and these only one by one.
    pub names: Vec<String>,
}

/// What a sandbox is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// Its image. It must have `/bin/sh`, `cat`, `mkdir`, `sleep`, `wc`, and the folder `/sandbox`, of a
    /// user that is not root.
    pub image: String,
    /// The processors it may use at once.
    pub cpus: u32,
    /// The memory it may use, in GiB.
    pub memory_gb: u32,
}

impl Template {
    /// A sandbox of `image` with 4 processors and 8 GiB: OpenShell's own 2 and 4 are too little for
    /// many builds.
    #[must_use]
    pub fn new(image: impl Into<String>) -> Self {
        Self {
            image: image.into(),
            cpus: 4,
            memory_gb: 8,
        }
    }
}

/// The sandboxes of a gateway.
#[derive(Debug, Clone)]
pub struct OpenShellProvider {
    workspace: Arc<Workspace>,
    templates: BTreeMap<String, Template>,
    names: Vec<String>,
}

impl OpenShellProvider {
    /// Those of the gateway `options` say. It is connected to when first used.
    #[must_use]
    pub fn new(options: OpenShellOptions) -> Self {
        Self {
            workspace: Arc::new(Workspace {
                gateway: Gateway::new(options.gateway),
                name: options.workspace,
            }),
            templates: options.templates,
            names: options.names,
        }
    }

    fn sandbox(&self, id: SandboxId) -> Arc<dyn Sandbox> {
        Arc::new(OpenShellSandbox {
            workspace: self.workspace.clone(),
            id,
        })
    }

    /// The sandbox asked for, whole: nothing is left to the gateway's defaults nor to the image's.
    fn request(
        &self,
        id: &SandboxId,
        template: &Template,
        labels: &Labels,
        bundles: &[Bundle],
    ) -> CreateSandboxRequest {
        let endpoints: Vec<_> = bundles
            .iter()
            .flat_map(|bundle| bundle.profile.endpoints.clone())
            .collect();
        CreateSandboxRequest {
            workspace_scope: Some(self.workspace.scope()),
            name: id.as_str().to_owned(),
            labels: ours(labels).collect(),
            spec: Some(api::SandboxSpec {
                template: Some(SandboxTemplate {
                    image: template.image.clone(),
                    resources: Some(limits(template)),
                    ..SandboxTemplate::default()
                }),
                policy: Some(policy(open(&self.names, &endpoints))),
                command: IDLE.map(str::to_owned).to_vec(),
                environment: forge::environment(bundles),
                providers: bundles.iter().map(|bundle| bundle.profile.id.clone()).collect(),
                ..api::SandboxSpec::default()
            }),
            ..CreateSandboxRequest::default()
        }
    }
}

impl SandboxProvider for OpenShellProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            folders: false,
            listed: true,
            stops: true,
            // Its network is open for now (`policy`).
            egress_enforced: false,
            keeps_secrets: true,
        }
    }

    /// Only a sandbox made from the image tells.
    fn finds(&self, _program: &str) -> bool {
        true
    }

    fn create<'a>(&'a self, spec: &'a SandboxSpec) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>> {
        Box::pin(async move {
            if spec.folder.is_some() {
                return Err(Error::Unsupported("work in a folder of this machine"));
            }
            let name = spec
                .template
                .as_ref()
                .ok_or(Error::Unsupported("be made from no template"))?;
            let template = self.templates.get(name);
            let template = template.ok_or_else(|| Error::Failed(format!("there is no sandbox template {name}")))?;
            let id = new_id()?;
            let bundles = forge::bundles(id.as_str(), &spec.forges)?;
            // Before anything is made: a gateway that is away has nothing to be tidied up.
            let mut calls = self.workspace.gateway.calls().await?;
            let made = async {
                for (bundle, forge) in bundles.iter().zip(&spec.forges) {
                    self.workspace.keep(&mut calls, bundle, &forge.token).await?;
                }
                let request = self.request(&id, template, &spec.labels, &bundles);
                let asked = calls.create_sandbox(request).await;
                asked.map_err(|status| self.workspace.failed(&id, &status))?;
                self.workspace.ready(&id).await
            };
            if let Err(error) = made.await {
                // Its failure is what is said, not that of tidying up after it.
                let _ = self.destroy(&id).await;
                return Err(error);
            }
            Ok(self.sandbox(id))
        })
    }

    fn attach<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>> {
        Box::pin(async move {
            self.workspace.find(id).await?;
            Ok(self.sandbox(id.clone()))
        })
    }

    fn list<'a>(&'a self, labels: &'a Labels) -> BoxFuture<'a, Result<Vec<SandboxId>>> {
        Box::pin(async move {
            let mut calls = self.workspace.gateway.calls().await?;
            let selector: Vec<_> = ours(labels).map(|(name, value)| format!("{name}={value}")).collect();
            let mut request = ListSandboxesRequest {
                workspace_scope: Some(self.workspace.scope()),
                label_selector: selector.join(","),
                ..ListSandboxesRequest::default()
            };
            let mut found = Vec::new();
            loop {
                let page = calls.list_sandboxes(request.clone()).await;
                let page = page
                    .map_err(|status| self.workspace.gateway.refused(&status))?
                    .into_inner();
                let there = page.sandboxes.into_iter().filter(|sandbox| !going(sandbox));
                found.extend(
                    there
                        .filter_map(|sandbox| sandbox.metadata)
                        .map(|it| SandboxId::new(it.name)),
                );
                if page.next_page_token.is_empty() {
                    return Ok(found);
                }
                request.page_token = page.next_page_token;
            }
        })
    }

    fn stop<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            // One that starts can't be stopped before it did.
            if self.workspace.settled(id).await?.phase() == SandboxPhase::Stopped {
                return Ok(());
            }
            let mut calls = self.workspace.gateway.calls().await?;
            let request = StopSandboxRequest {
                workspace_scope: Some(self.workspace.scope()),
                name: id.as_str().to_owned(),
                ..StopSandboxRequest::default()
            };
            // It answers once it is stopped.
            let stopped = calls.stop_sandbox(request).await;
            stopped.map(drop).map_err(|status| self.workspace.failed(id, &status))
        })
    }

    fn start<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            match self.workspace.settled(id).await?.phase() {
                SandboxPhase::Ready => return Ok(()),
                // As when its gateway was restarted: it starts only once stopped.
                SandboxPhase::Error => self.stop(id).await?,
                // Stopped, ended by itself, or suspended, which nothing here does: what it held in
                // memory is then lost, its files are not.
                _ => {}
            }
            let mut calls = self.workspace.gateway.calls().await?;
            let request = StartSandboxRequest {
                workspace_scope: Some(self.workspace.scope()),
                name: id.as_str().to_owned(),
                ..StartSandboxRequest::default()
            };
            // It answers once it is starting.
            let asked = calls.start_sandbox(request).await;
            asked.map_err(|status| self.workspace.failed(id, &status))?;
            self.workspace.ready(id).await
        })
    }

    fn destroy<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut calls = self.workspace.gateway.calls().await?;
            self.workspace.forget(&mut calls, id).await?;
            let request = DeleteSandboxRequest {
                workspace_scope: Some(self.workspace.scope()),
                name: id.as_str().to_owned(),
                allow_missing: true,
                ..DeleteSandboxRequest::default()
            };
            let asked = calls.delete_sandbox(request).await;
            asked.map(drop).map_err(|status| self.workspace.failed(id, &status))
        })
    }

    fn renew<'a>(&'a self, name: &'a str, value: Option<&'a str>) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.workspace.renew(name, value))
    }
}

/// Where a gateway keeps the sandboxes.
#[derive(Debug)]
pub(crate) struct Workspace {
    pub(crate) gateway: Gateway,
    pub(crate) name: String,
}

impl Workspace {
    /// It, as a call names it.
    pub(crate) fn scope(&self) -> WorkspaceSelector {
        WorkspaceSelector {
            selection: Some(workspace_selector::Selection::Workspace(self.name.clone())),
        }
    }

    /// What a call about sandbox `id` that ended with `status` comes to.
    pub(crate) fn failed(&self, id: &SandboxId, status: &Status) -> Error {
        match status.code() {
            Code::NotFound => Error::Gone(id.clone()),
            _ => self.gateway.refused(status),
        }
    }

    /// Sandbox `id` as it is now: gone as soon as it is being deleted.
    pub(crate) async fn find(&self, id: &SandboxId) -> Result<api::Sandbox> {
        let mut calls = self.gateway.calls().await?;
        let request = GetSandboxRequest {
            workspace_scope: Some(self.scope()),
            name: id.as_str().to_owned(),
        };
        let found = calls.get_sandbox(request).await;
        let found = found.map_err(|status| self.failed(id, &status))?.into_inner().sandbox;
        found
            .filter(|sandbox| !going(sandbox))
            .ok_or_else(|| Error::Gone(id.clone()))
    }

    /// Waits for sandbox `id`, which starts, to be ready.
    async fn ready(&self, id: &SandboxId) -> Result<()> {
        let sandbox = self.settled(id).await?;
        match sandbox.phase() {
            SandboxPhase::Ready => Ok(()),
            _ => Err(Error::Failed(why(&sandbox))),
        }
    }

    /// Sandbox `id`, once it is in a phase that lasts: neither starting nor stopping. The gateway sets
    /// how long that may take.
    async fn settled(&self, id: &SandboxId) -> Result<api::Sandbox> {
        let mut calls = self.gateway.calls().await?;
        let request = WatchSandboxRequest {
            workspace_scope: Some(self.scope()),
            sandbox: id.as_str().to_owned(),
            follow_status: true,
            ..WatchSandboxRequest::default()
        };
        let watched = calls.watch_sandbox(request).await;
        let mut watched = watched.map_err(|status| self.failed(id, &status))?.into_inner();
        while let Some(event) = watched.message().await.map_err(|status| self.failed(id, &status))? {
            let Some(Payload::Sandbox(sandbox)) = event.payload else {
                continue;
            };
            match sandbox.phase() {
                SandboxPhase::Deleting => return Err(Error::Gone(id.clone())),
                SandboxPhase::Unspecified
                | SandboxPhase::Unknown
                | SandboxPhase::Provisioning
                | SandboxPhase::Starting
                | SandboxPhase::Stopping
                | SandboxPhase::Suspending => {}
                SandboxPhase::Ready
                | SandboxPhase::Error
                | SandboxPhase::Completed
                | SandboxPhase::Stopped
                | SandboxPhase::Suspended => return Ok(sandbox),
            }
        }
        Err(Error::Failed(format!("the gateway stopped saying how sandbox {id} is")))
    }
}

impl api::Sandbox {
    pub(crate) fn phase(&self) -> SandboxPhase {
        self.status
            .as_ref()
            .map_or(SandboxPhase::Unspecified, api::SandboxStatus::phase)
    }
}

/// Whether `sandbox` is being deleted: the gateway shows it until all of it is.
fn going(sandbox: &api::Sandbox) -> bool {
    sandbox.phase() == SandboxPhase::Deleting
}

/// Why `sandbox` does not run, as the gateway says it.
pub(crate) fn why(sandbox: &api::Sandbox) -> String {
    let conditions = sandbox.status.iter().flat_map(|status| &status.conditions);
    let said: Vec<_> = conditions
        .filter(|condition| condition.status != "True" && !condition.message.is_empty())
        .map(|condition| condition.message.as_str())
        .collect();
    if said.is_empty() {
        "the sandbox does not run, and the gateway does not say why".to_owned()
    } else {
        format!("the sandbox does not run: {}", said.join("; "))
    }
}

/// `labels`, and the one of every sandbox made here.
pub(crate) fn ours(labels: &Labels) -> impl Iterator<Item = (String, String)> {
    let ours = (OURS.0.to_owned(), OURS.1.to_owned());
    labels.clone().into_iter().chain([ours])
}

/// The size of a sandbox, as OpenShell hands it to what runs it.
fn limits(template: &Template) -> Struct {
    let object = |fields: Vec<(&str, Kind)>| Struct {
        fields: fields
            .into_iter()
            .map(|(name, kind)| (name.to_owned(), Value { kind: Some(kind) }))
            .collect::<BTreeMap<_, _>>(),
    };
    let limits = object(vec![
        ("cpu", Kind::StringValue(template.cpus.to_string())),
        ("memory", Kind::StringValue(format!("{}Gi", template.memory_gb))),
    ]);
    object(vec![("limits", Kind::StructValue(limits))])
}

/// The name of a new sandbox, given rather than asked for: one whose creation is cut short is found
/// to be destroyed. 19 characters, the most a gateway takes that names sandboxes for the web too; as
/// random as they can be, for one is never to be another's.
fn new_id() -> Result<SandboxId> {
    let mut random = [0; 7];
    getrandom::fill(&mut random).map_err(|error| Error::Failed(format!("no random bytes: {error}")))?;
    let mut name = "garg-".to_owned();
    for byte in random {
        let _ = write!(name, "{byte:02x}");
    }
    Ok(SandboxId::new(name))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use gargouille_sandbox::{Access, Command, Forge, ForgeKind, Repository, Secret};

    use super::*;
    use crate::fake::FakeGateway;

    fn provider(gateway: &FakeGateway) -> OpenShellProvider {
        OpenShellProvider::new(OpenShellOptions {
            gateway: gateway.options(),
            workspace: "default".to_owned(),
            templates: BTreeMap::from([
                ("small".to_owned(), Template::new("an/image:1")),
                (
                    "large".to_owned(),
                    Template {
                        cpus: 16,
                        memory_gb: 64,
                        ..Template::new("another/image:2")
                    },
                ),
            ]),
            names: Vec::new(),
        })
    }

    fn from(template: &str) -> SandboxSpec {
        SandboxSpec {
            template: Some(template.to_owned()),
            ..SandboxSpec::default()
        }
    }

    fn labels(all: &[(&str, &str)]) -> Labels {
        all.iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[tokio::test]
    async fn a_sandbox_is_asked_for_whole() {
        let gateway = FakeGateway::start().await;
        let spec = SandboxSpec {
            labels: labels(&[("session", "1")]),
            ..from("small")
        };
        let sandbox = provider(&gateway).create(&spec).await.expect("it is made");
        let asked = gateway.created().remove(0);
        assert_eq!(asked.name, sandbox.id().as_str());
        assert!(asked.name.len() <= 19, "{}", asked.name);
        let asked_labels = asked.labels.into_iter().collect::<Labels>();
        assert_eq!(asked_labels, labels(&[("session", "1"), ("made-by", "gargouille")]));
        let asked = asked.spec.expect("what it is made of");
        assert!(asked.policy.is_some(), "the image's own would be taken");
        let template = asked.template.expect("its image");
        assert_eq!(template.image, "an/image:1");
        let size = format!("{:?}", template.resources);
        assert!(
            size.contains(r#"StringValue("4")"#) && size.contains(r#"StringValue("8Gi")"#),
            "{size}"
        );
    }

    #[tokio::test]
    async fn a_sandbox_is_waited_for() {
        let gateway = FakeGateway::start().await;
        gateway.makes_through(&[(SandboxPhase::Provisioning, "pulling"), (SandboxPhase::Ready, "")]);
        provider(&gateway).create(&from("small")).await.expect("it is made");
        // The gateway lost before it was.
        gateway.makes_through(&[(SandboxPhase::Provisioning, "pulling")]);
        let refused = provider(&gateway).create(&from("small")).await;
        assert!(refused.is_err(), "it was never ready");
    }

    #[tokio::test]
    async fn one_that_does_not_start_is_said_and_not_left() {
        let gateway = FakeGateway::start().await;
        gateway.makes_through(&[
            (SandboxPhase::Provisioning, "pulling"),
            (SandboxPhase::Error, "no such image"),
        ]);
        let provider = provider(&gateway);
        let refused = provider.create(&from("small")).await.map(drop);
        assert_eq!(
            refused.expect_err("it does not start").to_string(),
            "the sandbox does not run: no such image"
        );
        let id = SandboxId::new(gateway.created().remove(0).name);
        assert!(matches!(provider.attach(&id).await, Err(Error::Gone(_))), "it is left");
    }

    #[tokio::test]
    async fn a_gateway_that_refuses_us_is_asked_once() {
        let gateway = FakeGateway::start().await;
        gateway.set_version("0.1.12");
        assert!(
            provider(&gateway).create(&from("small")).await.is_err(),
            "it is too old"
        );
        assert_eq!(gateway.asked_for_health(), 1);
    }

    #[tokio::test]
    async fn a_sandbox_is_made_from_the_template_named() {
        let gateway = FakeGateway::start().await;
        let provider = provider(&gateway);
        provider.create(&from("large")).await.expect("it is made");
        let template = gateway.created().remove(0).spec.and_then(|spec| spec.template);
        let template = template.expect("its image");
        assert_eq!(template.image, "another/image:2");
        assert!(format!("{:?}", template.resources).contains(r#"StringValue("64Gi")"#));
        let refused = provider.create(&from("none")).await.map(drop);
        assert_eq!(
            refused.expect_err("there is none").to_string(),
            "there is no sandbox template none"
        );
        let refused = provider.create(&SandboxSpec::default()).await;
        assert!(matches!(refused, Err(Error::Unsupported(_))), "{refused:?}");
        assert_eq!(gateway.created().len(), 1);
    }

    /// One that uses a repository of github.com, by a token named `name`.
    fn using(name: &str) -> SandboxSpec {
        SandboxSpec {
            forges: vec![Forge {
                kind: ForgeKind::GitHub,
                git: "https://github.com".to_owned(),
                api: "https://api.github.com".to_owned(),
                repositories: vec![Repository {
                    path: "acme/widget".to_owned(),
                    number: 7,
                    access: Access::Read,
                }],
                graphql: false,
                token: Secret {
                    name: name.to_owned(),
                    value: "hidden".to_owned(),
                },
            }],
            ..from("small")
        }
    }

    #[tokio::test]
    async fn a_token_goes_to_the_gateway_beside_the_sandbox_and_goes_with_it() {
        let gateway = FakeGateway::start().await;
        gateway.put_provider("the-user-s-own", HashMap::new());
        let provider = provider(&gateway);
        let sandbox = provider.create(&using("a")).await.expect("it is made");
        let other = provider.create(&using("a")).await.expect("it is made");
        let asked = gateway.created().remove(0);
        assert!(
            !format!("{asked:?}").contains("hidden"),
            "the sandbox is told the token"
        );
        let name = format!("{}-github", sandbox.id());
        assert_eq!(
            asked.spec.expect("what it is made of").providers,
            std::slice::from_ref(&name)
        );
        let profiles = |gateway: &FakeGateway| gateway.profiles().into_iter().map(|it| it.id).collect::<Vec<_>>();
        assert_eq!(profiles(&gateway).len(), 3);
        for _ in 0..2 {
            provider.destroy(sandbox.id()).await.expect("it is destroyed, or was");
        }
        let left = profiles(&gateway);
        assert_eq!(left.len(), 2, "the user's and the other sandbox's are left");
        assert!(!left.contains(&name));
        assert_eq!(gateway.secrets().len(), 2);
        provider.destroy(other.id()).await.expect("it is destroyed");
        assert_eq!(profiles(&gateway), ["the-user-s-own"]);
    }

    #[tokio::test]
    async fn nothing_is_left_of_a_sandbox_that_is_not_made() {
        let gateway = FakeGateway::start().await;
        let provider = provider(&gateway);
        gateway.makes_through(&[(SandboxPhase::Error, "no such image")]);
        assert!(provider.create(&using("a")).await.is_err(), "it does not start");
        assert_eq!((gateway.profiles().len(), gateway.secrets().len()), (0, 0));
        gateway.refuses_profiles("a rule is wrong");
        let refused = provider.create(&using("a")).await.map(drop);
        assert_eq!(
            refused.expect_err("it can't be held").to_string(),
            "the gateway refused the rules of the repositories: a rule is wrong"
        );
        assert_eq!(gateway.created().len(), 1, "a sandbox is made without them");
    }

    #[tokio::test]
    async fn a_token_is_renewed_and_taken_by_its_name_whatever_the_pages() {
        let gateway = FakeGateway::start().await;
        // Not made here, though it says the same.
        gateway.put_provider("the-user-s-own", [("GH_TOKEN".to_owned(), "a:write".to_owned())].into());
        let provider = provider(&gateway);
        for name in ["a:write", "b", "a:write"] {
            provider.create(&using(name)).await.expect("it is made");
        }
        let kept = |value: &str| gateway.secrets().iter().filter(|(_, it)| it == value).count();
        provider.renew("a:write", Some("new")).await.expect("it is renewed");
        assert_eq!((kept("new"), kept("hidden"), kept("theirs")), (2, 1, 1));
        provider.renew("a:write", None).await.expect("it is taken");
        assert_eq!((kept("new"), kept("hidden"), kept("theirs")), (0, 1, 1));
        provider
            .renew("a:write", Some("again"))
            .await
            .expect("it is given back");
        assert_eq!((kept("again"), kept("hidden"), kept("theirs")), (2, 1, 1));
        provider.renew("nobody-s", Some("new")).await.expect("nothing to do");
    }

    /// Every phase a sandbox may be found in, and those it goes through from there by itself.
    const FOUND: [&[SandboxPhase]; 8] = [
        &[SandboxPhase::Provisioning, SandboxPhase::Ready],
        &[SandboxPhase::Starting, SandboxPhase::Ready],
        &[SandboxPhase::Ready],
        &[SandboxPhase::Stopping, SandboxPhase::Stopped],
        &[SandboxPhase::Stopped],
        &[SandboxPhase::Suspended],
        &[SandboxPhase::Completed],
        &[SandboxPhase::Error],
    ];

    #[tokio::test]
    async fn a_sandbox_is_started_and_stopped_from_every_phase() {
        let gateway = FakeGateway::start().await;
        let provider = provider(&gateway);
        let sandbox = provider.create(&from("small")).await.expect("it is made");
        let id = sandbox.id();
        for phases in FOUND {
            gateway.goes_through(id.as_str(), phases);
            let started = provider.start(id).await;
            assert!(started.is_ok(), "{phases:?}: {started:?}");
            assert_eq!(gateway.phase(id.as_str()), SandboxPhase::Ready, "{phases:?}");
            gateway.goes_through(id.as_str(), phases);
            let stopped = provider.stop(id).await;
            assert!(stopped.is_ok(), "{phases:?}: {stopped:?}");
            assert_eq!(gateway.phase(id.as_str()), SandboxPhase::Stopped, "{phases:?}");
        }
    }

    #[tokio::test]
    async fn one_that_failed_says_why_it_runs_nothing() {
        let gateway = FakeGateway::start().await;
        let sandbox = provider(&gateway).create(&from("small")).await.expect("it is made");
        gateway.goes_through(sandbox.id().as_str(), &[SandboxPhase::Error]);
        let refused = sandbox.exec(Command::new("agent", [""; 0])).await.map(drop);
        assert_eq!(
            refused.expect_err("nothing runs there").to_string(),
            "the sandbox does not run, and the gateway does not say why"
        );
    }

    #[tokio::test]
    async fn only_those_made_here_and_not_going_are_listed_whatever_the_pages() {
        let gateway = FakeGateway::start().await;
        let provider = provider(&gateway);
        let mut made = Vec::new();
        for _ in 0..3 {
            made.push(provider.create(&from("small")).await.expect("it is made").id().clone());
        }
        gateway.put("the-user-s-own");
        gateway.goes_through(made.remove(0).as_str(), &[SandboxPhase::Deleting]);
        made.sort();
        assert_eq!(provider.list(&Labels::new()).await.expect("they are listed"), made);
    }
}
