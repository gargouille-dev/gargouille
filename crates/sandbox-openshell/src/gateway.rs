//! The connection to a gateway: made at the first call, kept for the next ones, and made again by
//! itself when it is lost.

use std::error::Error as _;
use std::time::Duration;

use gargouille_sandbox::{Error, Result};
use semver::Version;
use tokio::sync::OnceCell;
use tonic::metadata::{Ascii, MetadataValue};
use tonic::service::Interceptor;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint, Identity};
use tonic::{Code, Request, Status};

use crate::protocol::openshell::v1::HealthRequest;
use crate::protocol::openshell::v1::open_shell_client::OpenShellClient;

/// The oldest gateway spoken to: the release `proto/` is from.
const OLDEST: Version = Version::new(0, 1, 15);

/// How long a gateway has to answer when connecting, and a silent one before it is taken for lost.
const PATIENCE: Duration = Duration::from_secs(10);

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
pub(crate) type Calls = OpenShellClient<InterceptedService<Channel, Token>>;

/// A gateway, connected to when first called.
#[derive(Debug)]
pub(crate) struct Gateway {
    options: GatewayOptions,
    calls: OnceCell<Calls>,
}

impl Gateway {
    pub(crate) fn new(options: GatewayOptions) -> Self {
        Self {
            options,
            calls: OnceCell::new(),
        }
    }

    /// Its calls, once it answered and its version is one we speak to. One that did not is tried
    /// again the next time.
    pub(crate) async fn calls(&self) -> Result<Calls> {
        self.calls.get_or_try_init(|| self.connect()).await.cloned()
    }

    async fn connect(&self) -> Result<Calls> {
        let token = Token::of(&self.options.sign_in).ok_or_else(|| self.failed("can't be given this token"))?;
        let channel = self
            .endpoint()
            .map_err(|error| self.failed(&format!("can't be connected to: {}", cause(&error))))?
            .connect()
            .await
            .map_err(|error| self.failed(&format!("can't be reached: {}", cause(&error))))?;
        let mut calls = OpenShellClient::with_interceptor(channel, token);
        let health = calls.health(HealthRequest {}).await;
        let version = health.map_err(|status| self.refused(&status))?.into_inner().version;
        if !is_spoken_to(&version) {
            return Err(self.failed(&format!("is version {version}: {OLDEST} or later is needed")));
        }
        Ok(calls)
    }

    fn endpoint(&self) -> std::result::Result<Endpoint, tonic::transport::Error> {
        let endpoint = Endpoint::from_shared(self.options.address.clone())?
            .connect_timeout(PATIENCE)
            .http2_keep_alive_interval(PATIENCE)
            .keep_alive_timeout(PATIENCE);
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

/// The user's token, sent with every call.
#[derive(Clone)]
pub(crate) struct Token(Option<MetadataValue<Ascii>>);

impl Token {
    /// That of `sign_in`; `None` when it can't be sent.
    fn of(sign_in: &SignIn) -> Option<Self> {
        let SignIn::Token(token) = sign_in else {
            return Some(Self(None));
        };
        let mut header: MetadataValue<Ascii> = format!("Bearer {token}").parse().ok()?;
        header.set_sensitive(true);
        Some(Self(Some(header)))
    }
}

impl Interceptor for Token {
    fn call(&mut self, mut request: Request<()>) -> std::result::Result<Request<()>, Status> {
        if let Some(header) = &self.0 {
            request.metadata_mut().insert("authorization", header.clone());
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
