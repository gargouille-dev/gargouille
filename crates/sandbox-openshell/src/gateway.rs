//! The connection to a gateway: made at the first call, kept for the next ones, and made again by
//! itself when it is lost.

use std::error::Error as _;
use std::net::IpAddr;
use std::time::Duration;

use gargouille_sandbox::{Error, Result};
use semver::Version;
use tokio::sync::OnceCell;
use tonic::metadata::errors::InvalidMetadataValue;
use tonic::metadata::{Ascii, MetadataValue};
use tonic::service::Interceptor;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint, Identity, Uri};
use tonic::{Code, GrpcMethod, Request, Status};

use crate::protocol::openshell::v1::HealthRequest;
use crate::protocol::openshell::v1::open_shell_client::OpenShellClient;

/// The oldest gateway spoken to: the release `proto/` is from, its candidates included. No newest
/// one: the protocol grows by additions, and who updates OpenShell before Gargouille is not to be
/// locked out. A call a newer gateway no longer has is refused, and said.
const OLDEST: Version = Version::new(0, 1, 15);

/// How long a gateway has to take a connection, and to show it is still there on one that is silent.
const SILENCE: Duration = Duration::from_secs(10);

/// How long a gateway has to answer a call.
const PATIENCE: Duration = Duration::from_mins(1);

/// The calls that take as long as they need. An image is fetched before a sandbox is created; one
/// started or stopped answers once what runs it has done so; the others last as long as what they
/// follow. A gateway gone is noticed all the same ([`SILENCE`]).
const PATIENT: [&str; 5] = [
    "CreateSandbox",
    "StartSandbox",
    "StopSandbox",
    "WatchSandbox",
    "ExecSandboxInteractive",
];

/// Where a gateway is, and who the user is there.
#[derive(Debug, Clone)]
pub struct GatewayOptions {
    /// Its address: `https://gateway.example.com:17670`.
    pub address: String,
    /// The authority its certificate is from, as PEM; `None`: one the system trusts.
    pub authority: Option<String>,
    /// How the user signs in.
    pub sign_in: SignIn,
}

/// How the user signs in to a gateway. Its `Debug` says which way only.
#[derive(Clone)]
pub enum SignIn {
    /// Not at all: a gateway that asks for nothing.
    Anonymous,
    /// With a token.
    Token(String),
    /// With a certificate of theirs, as a gateway on this computer asks.
    Certificate {
        /// The certificate, as PEM.
        certificate: String,
        /// Its private key, as PEM.
        key: String,
    },
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Anonymous => "Anonymous",
            Self::Token(_) => "Token(..)",
            Self::Certificate { .. } => "Certificate { .. }",
        })
    }
}

/// The gateway's calls, signed in.
pub(crate) type Calls = OpenShellClient<InterceptedService<Channel, Caller>>;

/// A gateway, connected to when first called. Other options are another gateway: a token or a
/// certificate renewed makes a new one.
#[derive(Debug)]
pub(crate) struct Gateway {
    options: GatewayOptions,
    patience: Duration,
    calls: OnceCell<Calls>,
}

impl Gateway {
    pub(crate) fn new(options: GatewayOptions) -> Self {
        Self {
            options,
            patience: PATIENCE,
            calls: OnceCell::new(),
        }
    }

    /// Its calls, once it answered and its version is one we speak to. One that did not is tried
    /// again the next time.
    pub(crate) async fn calls(&self) -> Result<Calls> {
        self.calls.get_or_try_init(|| self.connect()).await.cloned()
    }

    async fn connect(&self) -> Result<Calls> {
        let token = bearer(&self.options.sign_in).map_err(|_| self.failed("can't be given this token"))?;
        let endpoint = self
            .endpoint()
            .map_err(|error| self.failed(&format!("can't be connected to: {}", cause(&error))))?;
        // However the user signs in: what a session does goes there, and its secrets.
        if !is_private(endpoint.uri()) {
            return Err(self.failed("is not spoken to in the clear, for anyone on the way to read: it needs https"));
        }
        let caller = Caller {
            token,
            patience: self.patience,
        };
        let channel = endpoint
            .connect()
            .await
            .map_err(|error| self.failed(&format!("can't be reached: {}", cause(&error))))?;
        let mut calls = OpenShellClient::with_interceptor(channel, caller);
        let health = calls.health(HealthRequest {}).await;
        let version = health.map_err(|status| self.refused(&status))?.into_inner().version;
        if !is_spoken_to(&version) {
            return Err(self.failed(&format!("is version {version}: {OLDEST} or later is needed")));
        }
        Ok(calls)
    }

    fn endpoint(&self) -> std::result::Result<Endpoint, tonic::transport::Error> {
        let endpoint = Endpoint::from_shared(self.options.address.clone())?
            .connect_timeout(SILENCE)
            .http2_keep_alive_interval(SILENCE)
            .keep_alive_timeout(SILENCE)
            .keep_alive_while_idle(true);
        if endpoint.uri().scheme_str() != Some("https") {
            return Ok(endpoint);
        }
        let mut tls = match &self.options.authority {
            Some(authority) => ClientTlsConfig::new().ca_certificate(Certificate::from_pem(authority)),
            None => ClientTlsConfig::new().with_native_roots(),
        };
        if let SignIn::Certificate { certificate, key } = &self.options.sign_in {
            tls = tls.identity(Identity::from_pem(certificate, key));
        }
        endpoint.tls_config(tls)
    }

    /// What the user is told of a call that ended with `status`.
    pub(crate) fn refused(&self, status: &Status) -> Error {
        let said = status.message();
        self.failed(&match status.code() {
            Code::Unauthenticated => format!("refused the sign-in: {said}"),
            // What a call given up comes to, here or there.
            Code::Cancelled | Code::DeadlineExceeded => "does not answer".to_owned(),
            Code::PermissionDenied => format!("doesn't allow this: {said}"),
            // The connection's, not the gateway's: its cause says more than it does.
            Code::Unavailable | Code::Unknown if status.source().is_some() => {
                format!("can't be reached: {}", cause(status))
            }
            _ => format!("said: {said}"),
        })
    }

    fn failed(&self, what: &str) -> Error {
        Error::Failed(format!("the OpenShell gateway at {} {what}", self.options.address))
    }
}

/// Whether a gateway of this version is recent enough: a release's candidates speak as it does.
fn is_spoken_to(version: &str) -> bool {
    Version::parse(version).is_ok_and(|version| {
        (version.major, version.minor, version.patch) >= (OLDEST.major, OLDEST.minor, OLDEST.patch)
    })
}

/// What `error` comes down to: the errors around it say only that something failed.
fn cause(error: &dyn std::error::Error) -> String {
    let mut cause = error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    cause.to_string()
}

/// Whether nobody else reads what is sent to `address`: by TLS, or without leaving this computer.
fn is_private(address: &Uri) -> bool {
    let host = address.host().unwrap_or_default();
    let number = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>();
    address.scheme_str() == Some("https")
        || host.eq_ignore_ascii_case("localhost")
        || number.is_ok_and(|number| number.is_loopback())
}

/// The token of `sign_in`, if that is how, as a call brings it.
fn bearer(sign_in: &SignIn) -> std::result::Result<Option<MetadataValue<Ascii>>, InvalidMetadataValue> {
    let SignIn::Token(token) = sign_in else {
        return Ok(None);
    };
    let mut header: MetadataValue<Ascii> = format!("Bearer {token}").parse()?;
    header.set_sensitive(true);
    Ok(Some(header))
}

/// What every call brings: the user's token, and how long the answer is waited for.
#[derive(Clone)]
pub(crate) struct Caller {
    token: Option<MetadataValue<Ascii>>,
    patience: Duration,
}

impl Interceptor for Caller {
    fn call(&mut self, mut request: Request<()>) -> std::result::Result<Request<()>, Status> {
        if let Some(token) = &self.token {
            request.metadata_mut().insert("authorization", token.clone());
        }
        let method = request.extensions().get::<GrpcMethod<'static>>();
        if method.is_none_or(|method| !PATIENT.contains(&method.method())) {
            request.set_timeout(self.patience);
        }
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeGateway;

    /// What connecting to a gateway with `options` says.
    async fn said(options: GatewayOptions) -> String {
        let connected = Gateway::new(options).calls().await;
        connected.map(drop).expect_err("it can't connect").to_string()
    }

    #[tokio::test]
    async fn a_gateway_that_answers_is_connected_to_once() {
        let fake = FakeGateway::start().await;
        let gateway = Gateway::new(fake.options());
        for _ in 0..2 {
            gateway.calls().await.expect("it answers");
        }
        assert_eq!(fake.asked_for_health(), 1);
    }

    #[tokio::test]
    async fn a_gateway_not_there_is_said_then_tried_again() {
        let fake = FakeGateway::start().await;
        let options = fake.options();
        fake.set_version("0.1.12");
        let gateway = Gateway::new(options.clone());
        assert!(gateway.calls().await.is_err());
        fake.set_version("0.1.15");
        gateway.calls().await.expect("it was updated");
        drop(fake);
        let said = said(options.clone()).await;
        assert!(
            said.starts_with(&format!(
                "the OpenShell gateway at {} can't be reached: ",
                options.address
            )),
            "{said}"
        );
    }

    #[tokio::test]
    async fn a_gateway_too_old_is_said() {
        let fake = FakeGateway::start().await;
        fake.set_version("0.1.12");
        let said = said(fake.options()).await;
        assert!(said.ends_with("is version 0.1.12: 0.1.15 or later is needed"), "{said}");
    }

    #[test]
    fn a_release_candidate_speaks_as_its_release() {
        for version in ["0.1.15-pre.5", "0.1.15", "0.2.0", "1.0.0"] {
            assert!(is_spoken_to(version), "{version}");
        }
        for version in ["0.1.14", "0.1.14-pre.9", "", "dev"] {
            assert!(!is_spoken_to(version), "{version}");
        }
    }

    #[tokio::test]
    async fn a_sign_in_refused_is_said_without_the_token() {
        let fake = FakeGateway::start().await;
        fake.only_with("Bearer right");
        let signed = |token: &str| GatewayOptions {
            sign_in: SignIn::Token(token.to_owned()),
            ..fake.options()
        };
        Gateway::new(signed("right")).calls().await.expect("it is signed in");
        for wrong in ["hidden", "hidden\n"] {
            let options = signed(wrong);
            let printed = format!("{options:?}");
            let said = said(options).await;
            assert!(
                !said.contains("hidden") && !printed.contains("hidden"),
                "the token is said"
            );
        }
        let said = said(signed("wrong")).await;
        assert!(said.ends_with("refused the sign-in: who are you?"), "{said}");
    }

    #[tokio::test]
    async fn nothing_is_sent_for_others_to_read() {
        let certificate = SignIn::Certificate {
            certificate: String::new(),
            key: String::new(),
        };
        for sign_in in [SignIn::Token("hidden".to_owned()), certificate, SignIn::Anonymous] {
            let options = GatewayOptions {
                address: "http://gateway.example.com:17670".to_owned(),
                authority: None,
                sign_in,
            };
            let said = said(options).await;
            assert!(said.ends_with("it needs https"), "{said}");
        }
        for (address, private) in [
            ("https://gateway.example.com", true),
            ("HTTPS://Gateway.Example.com", true),
            ("HTTP://LocalHost:1", true),
            ("HTTP://Gateway.Example.com", false),
            ("http://127.0.0.1:1", true),
            ("http://[::1]:1", true),
            ("http://localhost:1", true),
            ("http://localhost.example.com", false),
            ("http://192.168.1.2", false),
        ] {
            assert_eq!(is_private(&address.parse().expect("an address")), private, "{address}");
        }
    }

    #[tokio::test]
    async fn a_gateway_that_does_not_answer_is_said() {
        let fake = FakeGateway::start().await;
        fake.is_silent();
        let gateway = Gateway {
            patience: Duration::from_millis(50),
            ..Gateway::new(fake.options())
        };
        let connected = tokio::time::timeout(Duration::from_secs(5), gateway.calls()).await;
        let refused = connected.expect("it is given up").map(drop);
        let said = refused.expect_err("it says nothing").to_string();
        assert!(said.ends_with(" does not answer"), "{said}");
    }

    /// It is given up here: nothing there reads how long it had.
    #[tokio::test]
    async fn a_server_that_ignores_how_long_it_has_is_given_up() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("its own"));
        let held = tokio::spawn(async move { listener.accept().await.map(|(stream, _)| stream) });
        let gateway = Gateway {
            patience: Duration::from_millis(50),
            ..Gateway::new(GatewayOptions {
                address,
                authority: None,
                sign_in: SignIn::Anonymous,
            })
        };
        let connected = tokio::time::timeout(Duration::from_secs(5), gateway.calls()).await;
        let refused = connected.expect("it is given up").map(drop);
        let said = refused.expect_err("it says nothing").to_string();
        assert!(said.ends_with(" does not answer"), "{said}");
        assert!(held.await.expect("it took the connection").is_ok());
    }

    #[test]
    fn only_a_call_that_answers_at_once_is_given_up() {
        let mut caller = Caller {
            token: None,
            patience: PATIENCE,
        };
        for (method, given_up) in [("GetSandbox", true), ("CreateSandbox", false), ("StopSandbox", false)] {
            let mut request = Request::new(());
            request
                .extensions_mut()
                .insert(GrpcMethod::new("openshell.v1.OpenShell", method));
            let sent = caller.call(request).expect("it is sent");
            assert_eq!(sent.metadata().contains_key("grpc-timeout"), given_up, "{method}");
        }
    }

    #[tokio::test]
    async fn an_address_that_is_none_is_said() {
        let options = GatewayOptions {
            address: "not an address".to_owned(),
            authority: None,
            sign_in: SignIn::Anonymous,
        };
        let said = said(options).await;
        assert!(said.contains("at not an address can't be connected to: "), "{said}");
    }
}
