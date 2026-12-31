//! A forge of the tests' own: git over HTTPS, by git's own server, and an API that says `{}` to
//! whatever it is asked. It takes one token, and keeps what it was asked with it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncBufReadExt, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio_rustls::TlsAcceptor;

/// The forge, until the test ends.
pub(crate) struct FakeForge {
    root: tempfile::TempDir,
    state: Arc<Mutex<State>>,
}

struct State {
    token: String,
    /// Every request that brought the token, `POST /api/v3/repos/acme/widget/pulls`.
    asked: Vec<String>,
    /// Everything a request brought to sign in with that is not the token.
    wrong: Vec<String>,
}

/// What a request is, its body read.
struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl FakeForge {
    /// One at `address`, with the certificate and the key of `folder` (`tls.crt`, `tls.key`), taking
    /// `token`, with an empty repository at each of `repositories`.
    pub(crate) async fn start(address: &str, folder: &Path, token: &str, repositories: &[&str]) -> Self {
        let certificates = CertificateDer::pem_file_iter(folder.join("tls.crt")).expect("the certificate is there");
        let key = PrivateKeyDer::from_pem_file(folder.join("tls.key")).expect("its key is there");
        #[allow(deprecated, reason = "the provider of the whole project: `docs/dependencies.md`")]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("they are known")
            .with_no_client_auth()
            .with_single_cert(certificates.map(|it| it.expect("a certificate")).collect(), key)
            .expect("the key is the certificate's");
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind(address).await.expect("the address is free");
        let root = tempfile::tempdir().expect("a folder");
        for repository in repositories {
            let folder = root.path().join(format!("{repository}.git"));
            git(&[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                &folder.to_string_lossy(),
            ])
            .await;
            git(&["-C", &folder.to_string_lossy(), "config", "http.receivepack", "true"]).await;
        }
        let state = Arc::new(Mutex::new(State {
            token: token.to_owned(),
            asked: Vec::new(),
            wrong: Vec::new(),
        }));
        let (served, folder) = (Arc::clone(&state), root.path().to_owned());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (acceptor, state, folder) = (acceptor.clone(), Arc::clone(&served), folder.clone());
                tokio::spawn(async move {
                    let mut stream = BufReader::new(acceptor.accept(stream).await.ok()?);
                    let request = read(&mut stream).await?;
                    let answer = answer(&state, folder, request).await;
                    stream.write_all(&answer).await.ok()?;
                    stream.shutdown().await.ok()
                });
            }
        });
        Self { root, state }
    }

    /// The requests that brought the token since last asked.
    pub(crate) fn asked(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.state).asked)
    }

    /// How many requests brought something else, since last asked.
    pub(crate) fn wrong(&self) -> usize {
        std::mem::take(&mut lock(&self.state).wrong).len()
    }

    /// It takes `token` from now on, and no other.
    pub(crate) fn takes(&self, token: &str) {
        token.clone_into(&mut lock(&self.state).token);
    }

    /// Whether `repository` has `branch`.
    pub(crate) fn has(&self, repository: &str, branch: &str) -> bool {
        self.root
            .path()
            .join(format!("{repository}.git/refs/heads/{branch}"))
            .exists()
    }
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn git(args: &[&str]) {
    let status = Command::new("git").args(args).status().await.expect("git is here");
    assert!(status.success(), "git {args:?}");
}

async fn read(stream: &mut (impl AsyncBufReadExt + Unpin)) -> Option<Request> {
    let mut line = String::new();
    stream.read_line(&mut line).await.ok()?;
    let mut words = line.split_whitespace().map(str::to_owned);
    let (method, target) = (words.next()?, words.next()?);
    let mut headers = Vec::new();
    loop {
        line.clear();
        stream.read_line(&mut line).await.ok()?;
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let mut request = Request {
        method,
        target,
        headers,
        body: Vec::new(),
    };
    if request.header("transfer-encoding").contains("chunked") {
        loop {
            line.clear();
            stream.read_line(&mut line).await.ok()?;
            let size = usize::from_str_radix(line.trim(), 16).ok()?;
            let mut chunk = vec![0; size + 2];
            stream.read_exact(&mut chunk).await.ok()?;
            request.body.extend_from_slice(&chunk[..size]);
            if size == 0 {
                break;
            }
        }
    } else {
        request.body = vec![0; request.header("content-length").parse().unwrap_or(0)];
        stream.read_exact(&mut request.body).await.ok()?;
    }
    Some(request)
}

impl Request {
    fn header(&self, name: &str) -> &str {
        let found = self.headers.iter().find(|(it, _)| it == name);
        found.map_or("", |(_, value)| value)
    }

    /// What it signs in with, if anything.
    fn token(&self) -> Option<String> {
        let (kind, value) = self.header("authorization").split_once(' ')?;
        if !kind.eq_ignore_ascii_case("basic") {
            return Some(value.to_owned());
        }
        let decoded = String::from_utf8(STANDARD.decode(value).ok()?).ok()?;
        Some(decoded.split_once(':')?.1.to_owned())
    }
}

async fn answer(state: &Mutex<State>, folder: PathBuf, request: Request) -> Vec<u8> {
    let signed_in = {
        let mut state = lock(state);
        let brought = request.token();
        let right = brought.as_deref() == Some(state.token.as_str());
        if right {
            state.asked.push(format!("{} {}", request.method, request.target));
        } else {
            state.wrong.extend(brought);
        }
        right
    };
    if !signed_in {
        return b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"forge\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
    }
    let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
    if path.starts_with("/api/") {
        return b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec();
    }
    // As a forge takes it, with `.git` or without.
    let end = path.find("/info/").or_else(|| path.rfind('/')).unwrap_or(path.len());
    let (repository, asked) = path.split_at(end);
    let repository = repository.strip_suffix(".git").unwrap_or(repository);
    let path = format!("{repository}.git{asked}");
    let mut server = Command::new("git")
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", folder)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("REQUEST_METHOD", &request.method)
        .env("CONTENT_TYPE", request.header("content-type"))
        .env("CONTENT_LENGTH", request.body.len().to_string())
        .env("HTTP_CONTENT_ENCODING", request.header("content-encoding"))
        .env("GIT_PROTOCOL", request.header("git-protocol"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("git is here");
    let mut stdin = server.stdin.take().expect("it is piped");
    let given = async {
        let _ = stdin.write_all(&request.body).await;
        drop(stdin);
    };
    let ((), said) = tokio::join!(given, server.wait_with_output());
    // Its answer, but for the first line.
    let mut said = said.expect("git answers").stdout;
    let mut answer = b"HTTP/1.1 200 OK\r\nConnection: close\r\n".to_vec();
    answer.append(&mut said);
    answer
}
