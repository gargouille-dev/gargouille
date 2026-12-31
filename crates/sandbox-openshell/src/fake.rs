//! A gateway in the tests' own process, over the network as a real one: what it answers is set by
//! the test.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::net::TcpListener;
use tokio::task::AbortHandle;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::BoxStream;
use tonic::transport::Server;
use tonic::{Request, Response, Status, Streaming, async_trait};

use crate::protocol::openshell::datamodel::v1::ObjectMeta;
use crate::protocol::openshell::v1::exec_sandbox_event::Payload;
use crate::protocol::openshell::v1::open_shell_server::{OpenShell, OpenShellServer};
use crate::protocol::openshell::v1::{
    CreateSandboxRequest, DeleteSandboxRequest, DeleteSandboxResponse, ExecSandboxEvent, ExecSandboxInput,
    ExecSandboxRequest, GetSandboxRequest, HealthRequest, HealthResponse, ListSandboxesRequest, ListSandboxesResponse,
    Sandbox, SandboxCondition, SandboxPhase, SandboxResponse, SandboxStatus, SandboxStreamEvent, StartSandboxRequest,
    StopSandboxRequest, WatchSandboxRequest, exec_sandbox_input as input, sandbox_stream_event,
};
use crate::{GatewayOptions, SignIn};

/// The gateway, gone with this.
pub(crate) struct FakeGateway {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
    server: AbortHandle,
}

#[derive(Default)]
struct State {
    version: String,
    /// What a call must bring as its `authorization`.
    authorization: Option<String>,
    asked_for_health: usize,
    silent: bool,
    /// Those created, as asked for.
    created: Vec<CreateSandboxRequest>,
    /// The phases a new sandbox goes through.
    phases: Vec<SandboxStatus>,
    sandboxes: BTreeMap<String, Sandbox>,
    /// By sandbox, the phases it is still to go through: it does while it is watched.
    coming: HashMap<String, Vec<SandboxStatus>>,
    /// What every command run says.
    says: Vec<Result<ExecSandboxEvent, Status>>,
    /// A command goes on once it said that.
    never_ends: bool,
    /// The last command run.
    ran: Option<ExecSandboxRequest>,
    /// A command reads all it is given before it says anything.
    reads_first: bool,
    /// The commands that did, with what they read.
    given: Vec<(ExecSandboxRequest, Vec<u8>)>,
}

impl State {
    /// Where sandbox `name` is.
    fn phase(&mut self, name: &str) -> Result<&mut SandboxStatus, Status> {
        let sandbox = self.sandboxes.get_mut(name);
        let sandbox = sandbox.ok_or_else(|| Status::not_found("sandbox not found"))?;
        Ok(sandbox.status.get_or_insert_default())
    }

    /// Puts sandbox `name` in the first of `phases`, the others to come.
    fn goes_through(&mut self, name: &str, mut phases: Vec<SandboxStatus>) -> Result<(), Status> {
        *self.phase(name)? = phases.remove(0);
        self.coming.insert(name.to_owned(), phases);
        Ok(())
    }
}

impl FakeGateway {
    /// One of the version we speak to, asking for no sign-in.
    pub(crate) async fn start() -> Self {
        let state = Arc::new(Mutex::new(State {
            version: "0.1.15".to_owned(),
            phases: vec![status(SandboxPhase::Provisioning, ""), status(SandboxPhase::Ready, "")],
            ..State::default()
        }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let service = OpenShellServer::new(Service(state.clone()));
        let serving = Server::builder()
            .add_service(service)
            .serve_with_incoming(TcpListenerStream::new(listener));
        let server = tokio::spawn(serving).abort_handle();
        Self { address, state, server }
    }

    pub(crate) fn options(&self) -> GatewayOptions {
        GatewayOptions {
            address: format!("http://{}", self.address),
            authority: None,
            sign_in: SignIn::Anonymous,
        }
    }

    pub(crate) fn set_version(&self, version: &str) {
        version.clone_into(&mut lock(&self.state).version);
    }

    /// From now on, it refuses a call that does not bring `authorization`.
    pub(crate) fn only_with(&self, authorization: &str) {
        lock(&self.state).authorization = Some(authorization.to_owned());
    }

    /// From now on, it takes connections and says nothing.
    pub(crate) fn is_silent(&self) {
        lock(&self.state).silent = true;
    }

    /// From now on, a new sandbox goes through `phases`, each with what the gateway says of it.
    pub(crate) fn makes_through(&self, phases: &[(SandboxPhase, &str)]) {
        lock(&self.state).phases = phases.iter().map(|&(phase, said)| status(phase, said)).collect();
    }

    /// Sandbox `name` is in the first of `phases`, and goes through the others while it is watched.
    pub(crate) fn goes_through(&self, name: &str, phases: &[SandboxPhase]) {
        let phases = phases.iter().map(|&phase| status(phase, "")).collect();
        lock(&self.state).goes_through(name, phases).expect("there is one");
    }

    /// The phase sandbox `name` is in.
    pub(crate) fn phase(&self, name: &str) -> SandboxPhase {
        lock(&self.state).phase(name).expect("there is one").phase()
    }

    /// From now on, every command run says this.
    pub(crate) fn says(&self, events: Vec<Result<Payload, Status>>) {
        let event = |payload| ExecSandboxEvent { payload: Some(payload) };
        lock(&self.state).says = events.into_iter().map(|said| said.map(event)).collect();
    }

    /// From now on, a command goes on once it said what it says.
    pub(crate) fn never_ends(&self) {
        lock(&self.state).never_ends = true;
    }

    /// The last command run, as asked for.
    pub(crate) fn ran(&self) -> Option<ExecSandboxRequest> {
        lock(&self.state).ran.clone()
    }

    /// Every command reads all it is given from now on, before it says anything.
    pub(crate) fn reads_first(&self) {
        lock(&self.state).reads_first = true;
    }

    /// The commands that read all they were given since last asked, with what that was.
    pub(crate) fn given(&self) -> Vec<(ExecSandboxRequest, Vec<u8>)> {
        std::mem::take(&mut lock(&self.state).given)
    }

    /// The sandboxes asked for, those destroyed since too.
    pub(crate) fn created(&self) -> Vec<CreateSandboxRequest> {
        lock(&self.state).created.clone()
    }

    /// Makes sandbox `name`, not asked for by this crate.
    pub(crate) fn put(&self, name: &str) {
        lock(&self.state)
            .sandboxes
            .insert(name.to_owned(), sandbox(name, HashMap::new()));
    }

    pub(crate) fn asked_for_health(&self) -> usize {
        lock(&self.state).asked_for_health
    }
}

impl Drop for FakeGateway {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One that is ready.
fn sandbox(name: &str, labels: HashMap<String, String>) -> Sandbox {
    Sandbox {
        metadata: Some(ObjectMeta {
            name: name.to_owned(),
            labels,
            ..ObjectMeta::default()
        }),
        status: Some(status(SandboxPhase::Ready, "")),
        ..Sandbox::default()
    }
}

fn status(phase: SandboxPhase, said: &str) -> SandboxStatus {
    SandboxStatus {
        phase: phase.into(),
        conditions: vec![SandboxCondition {
            status: "False".to_owned(),
            message: said.to_owned(),
            ..SandboxCondition::default()
        }],
        ..SandboxStatus::default()
    }
}

struct Service(Arc<Mutex<State>>);

impl Service {
    /// Its state, for a caller signed in.
    fn signed_in<T>(&self, request: &Request<T>) -> Result<MutexGuard<'_, State>, Status> {
        let state = lock(&self.0);
        let brought = request.metadata().get("authorization");
        match &state.authorization {
            Some(needed) if brought.is_none_or(|brought| brought != needed.as_str()) => {
                Err(Status::unauthenticated("who are you?"))
            }
            _ => Ok(state),
        }
    }
}

#[async_trait]
impl OpenShell for Service {
    type ExecSandboxInteractiveStream = BoxStream<ExecSandboxEvent>;
    type WatchSandboxStream = BoxStream<SandboxStreamEvent>;

    async fn health(&self, request: Request<HealthRequest>) -> Result<Response<HealthResponse>, Status> {
        if lock(&self.0).silent {
            std::future::pending::<()>().await;
        }
        let mut state = self.signed_in(&request)?;
        state.asked_for_health += 1;
        Ok(Response::new(HealthResponse {
            version: state.version.clone(),
            ..HealthResponse::default()
        }))
    }

    async fn create_sandbox(
        &self,
        request: Request<CreateSandboxRequest>,
    ) -> Result<Response<SandboxResponse>, Status> {
        let mut state = self.signed_in(&request)?;
        let request = request.into_inner();
        let sandbox = sandbox(&request.name, request.labels.clone());
        state.sandboxes.insert(request.name.clone(), sandbox);
        let phases = state.phases.clone();
        state.goes_through(&request.name, phases)?;
        state.created.push(request);
        Ok(Response::new(SandboxResponse::default()))
    }

    async fn get_sandbox(&self, request: Request<GetSandboxRequest>) -> Result<Response<SandboxResponse>, Status> {
        let state = self.signed_in(&request)?;
        let sandbox = state.sandboxes.get(&request.get_ref().name);
        Ok(Response::new(SandboxResponse {
            sandbox: Some(sandbox.ok_or_else(|| Status::not_found("sandbox not found"))?.clone()),
            ..SandboxResponse::default()
        }))
    }

    /// One a page.
    async fn list_sandboxes(
        &self,
        request: Request<ListSandboxesRequest>,
    ) -> Result<Response<ListSandboxesResponse>, Status> {
        let state = self.signed_in(&request)?;
        let request = request.into_inner();
        let page = request.page_token.parse().unwrap_or(0);
        let mut found = state.sandboxes.values().filter(|sandbox| {
            let labels = sandbox.metadata.as_ref().map(|it| &it.labels);
            let mut asked = request
                .label_selector
                .split(',')
                .filter_map(|label| label.split_once('='));
            asked.all(|(name, value)| labels.is_some_and(|labels| labels.get(name).is_some_and(|it| it == value)))
        });
        Ok(Response::new(ListSandboxesResponse {
            sandboxes: found.nth(page).cloned().into_iter().collect(),
            next_page_token: found.next().map_or(String::new(), |_| (page + 1).to_string()),
            ..ListSandboxesResponse::default()
        }))
    }

    async fn delete_sandbox(
        &self,
        request: Request<DeleteSandboxRequest>,
    ) -> Result<Response<DeleteSandboxResponse>, Status> {
        self.signed_in(&request)?.sandboxes.remove(&request.get_ref().name);
        Ok(Response::new(DeleteSandboxResponse::default()))
    }

    /// Answers once it is stopped, as a gateway does.
    async fn stop_sandbox(&self, request: Request<StopSandboxRequest>) -> Result<Response<SandboxResponse>, Status> {
        let mut state = self.signed_in(&request)?;
        let name = &request.get_ref().name;
        match state.phase(name)?.phase() {
            SandboxPhase::Provisioning | SandboxPhase::Starting => {
                return Err(Status::failed_precondition("sandbox must be Ready to stop"));
            }
            _ => state.goes_through(name, vec![status(SandboxPhase::Stopped, "")])?,
        }
        Ok(Response::new(SandboxResponse::default()))
    }

    /// Answers once it is starting, as a gateway does.
    async fn start_sandbox(&self, request: Request<StartSandboxRequest>) -> Result<Response<SandboxResponse>, Status> {
        let mut state = self.signed_in(&request)?;
        let name = &request.get_ref().name;
        match state.phase(name)?.phase() {
            SandboxPhase::Stopped | SandboxPhase::Completed | SandboxPhase::Suspended => {
                let phases = [SandboxPhase::Starting, SandboxPhase::Ready];
                state.goes_through(name, phases.map(|phase| status(phase, "")).to_vec())?;
            }
            SandboxPhase::Ready => {}
            _ => return Err(Status::failed_precondition("sandbox must be Stopped to start")),
        }
        Ok(Response::new(SandboxResponse::default()))
    }

    /// Says the phase it is in, then those to come, which are then behind it.
    async fn watch_sandbox(
        &self,
        request: Request<WatchSandboxRequest>,
    ) -> Result<Response<Self::WatchSandboxStream>, Status> {
        let mut state = self.signed_in(&request)?;
        let name = &request.get_ref().sandbox;
        let mut phases = vec![state.phase(name)?.clone()];
        phases.extend(state.coming.remove(name).unwrap_or_default());
        *state.phase(name)? = phases[phases.len() - 1].clone();
        let events: Vec<_> = phases
            .into_iter()
            .map(|status| {
                let sandbox = Sandbox {
                    status: Some(status),
                    ..Sandbox::default()
                };
                Ok(SandboxStreamEvent {
                    payload: Some(sandbox_stream_event::Payload::Sandbox(sandbox)),
                    ..SandboxStreamEvent::default()
                })
            })
            .collect();
        Ok(Response::new(Box::pin(tokio_stream::iter(events))))
    }

    async fn exec_sandbox_interactive(
        &self,
        request: Request<Streaming<ExecSandboxInput>>,
    ) -> Result<Response<Self::ExecSandboxInteractiveStream>, Status> {
        let mut input = request.into_inner();
        let Some(input::Payload::Start(start)) = input.message().await?.and_then(|input| input.payload) else {
            return Err(Status::invalid_argument("first message must be a start payload"));
        };
        if lock(&self.0).reads_first {
            let mut read = Vec::new();
            while let Some(input) = input.message().await? {
                if let Some(input::Payload::Stdin(stdin)) = input.payload {
                    read.extend_from_slice(&stdin);
                }
            }
            lock(&self.0).given.push((start.clone(), read));
        }
        let mut state = lock(&self.0);
        state.ran = Some(start.clone());
        let sandbox = state.sandboxes.get(&start.sandbox);
        match sandbox.map(Sandbox::phase) {
            Some(SandboxPhase::Ready) => {
                let says = tokio_stream::iter(state.says.clone());
                Ok(Response::new(if state.never_ends {
                    Box::pin(futures::StreamExt::chain(says, futures::stream::pending()))
                } else {
                    Box::pin(says)
                }))
            }
            Some(_) => Err(Status::failed_precondition("sandbox is not ready")),
            None => Err(Status::not_found("sandbox not found")),
        }
    }
}
