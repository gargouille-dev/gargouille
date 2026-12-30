//! A gateway in the tests' own process, over the network as a real one: what it answers is set by
//! the test.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::net::TcpListener;
use tokio::task::AbortHandle;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::BoxStream;
use tonic::transport::Server;
use tonic::{Request, Response, Status, Streaming, async_trait};

use crate::protocol::openshell::v1::open_shell_server::{OpenShell, OpenShellServer};
use crate::protocol::openshell::v1::{
    CreateSandboxRequest, DeleteSandboxRequest, DeleteSandboxResponse, ExecSandboxEvent, ExecSandboxInput,
    GetSandboxRequest, HealthRequest, HealthResponse, ListSandboxesRequest, ListSandboxesResponse, SandboxResponse,
    SandboxStreamEvent, StartSandboxRequest, StopSandboxRequest, WatchSandboxRequest,
};
use crate::{GatewayOptions, SignIn};

/// The gateway, gone with this.
pub(crate) struct FakeGateway {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
    server: AbortHandle,
}

struct State {
    version: String,
    /// What a call must bring as its `authorization`.
    authorization: Option<String>,
    asked_for_health: usize,
    silent: bool,
}

impl FakeGateway {
    /// One of the version we speak to, asking for no sign-in.
    pub(crate) async fn start() -> Self {
        let state = Arc::new(Mutex::new(State {
            version: "0.1.15".to_owned(),
            authorization: None,
            asked_for_health: 0,
            silent: false,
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

    async fn create_sandbox(&self, _: Request<CreateSandboxRequest>) -> Result<Response<SandboxResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn get_sandbox(&self, _: Request<GetSandboxRequest>) -> Result<Response<SandboxResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn list_sandboxes(
        &self,
        _: Request<ListSandboxesRequest>,
    ) -> Result<Response<ListSandboxesResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn delete_sandbox(
        &self,
        _: Request<DeleteSandboxRequest>,
    ) -> Result<Response<DeleteSandboxResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn stop_sandbox(&self, _: Request<StopSandboxRequest>) -> Result<Response<SandboxResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn start_sandbox(&self, _: Request<StartSandboxRequest>) -> Result<Response<SandboxResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn watch_sandbox(
        &self,
        _: Request<WatchSandboxRequest>,
    ) -> Result<Response<Self::WatchSandboxStream>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn exec_sandbox_interactive(
        &self,
        _: Request<Streaming<ExecSandboxInput>>,
    ) -> Result<Response<Self::ExecSandboxInteractiveStream>, Status> {
        Err(Status::unimplemented(""))
    }
}
