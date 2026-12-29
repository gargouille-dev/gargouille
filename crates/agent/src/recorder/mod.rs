//! Records a session with a real agent, for the replay in tests: `cargo xtask record-agent`.
//!
//! An ACP client for a developer at a terminal. It starts the agent, puts a tee on its
//! standard streams that records every message both ways, and drives the conversation from lines
//! of input:
//! - plain text is a prompt;
//! - `:cancel` cancels the turn (the line right after a prompt, or later while it runs; other
//!   lines wait for the turn to end);
//! - `:set <config id> <value>` sets a config option;
//! - `:image <file> [MIME type]` attaches an image to the next prompt (its MIME type from the
//!   file's extension when not given: PNG, JPEG, GIF, WebP), `:link <uri> <name>` a resource
//!   link; the next prompt is its text, then what was attached, in order, sent only when the
//!   agent takes it all, as Gargouille sends it;
//! - `:quit` (or the end of the input) closes the session, when the agent can, and stops.
//!
//! The session is new (`session/new`), or one opened before resumed (`session/resume`, with
//! [`Options::resume`]; never `session/load`).
//!
//! A permission request lists its options and reads a number (`c`: cancelled); a question form
//! reads each field (empty: its default; `:decline`, `:cancel`); a URL question is refused
//! (`-32602`), as Gargouille does. Other requests from the agent are answered "method not found".
//!
//! It asks for ACP v2, as Gargouille does: an agent answering 1 is asked again in v1 (the
//! deprecated fallback), and recorded in v1 from then on. Over v2 it then asks the agent's
//! sign-in state (`auth/status`) and its LLM providers (`providers/list`) when it advertised them,
//! as Gargouille does; it never sets a provider. A v2 turn ends with the agent's `idle`
//! state, not with the prompt's answer (its message's id).
//!
//! The client advertises what Gargouille will handle, so recordings cover it: over v1, plans,
//! question forms, sub-agents, notices, compaction and boolean config options; over v2, question
//! forms (v2 needs no capability for the rest). No file system, no terminal,
//! no URL questions. Its requests and answers are built with the same SDK types as the
//! [`Connection`](crate::Connection)'s, so they are the messages Gargouille sends: a recording
//! replays through it when it is answered the same way.
//!
//! Without a folder, the session runs in a throwaway one: placeholder files in a git repository.
//! The recording is [scrubbed](Scrubber) when it is written.

mod scrub;
mod show;
mod tee;

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    BooleanConfigOptionCapabilities, CancelNotification, ClientCapabilities, ClientSessionCapabilities,
    CloseSessionRequest, CompactionCapabilities, CreateElicitationResponse, ElicitationAcceptAction, ElicitationAction,
    ElicitationCapabilities, ElicitationContentValue, ElicitationFormCapabilities, Implementation, InitializeRequest,
    NewSessionRequest, NoticeCapabilities, PlanCapabilities, PromptRequest, RequestPermissionOutcome,
    RequestPermissionResponse, ResumeSessionRequest, SelectedPermissionOutcome, SessionConfigOptionValue,
    SessionConfigOptionsCapabilities, SetSessionConfigOptionRequest, SubagentCapabilities,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};
use tokio::sync::mpsc;

pub use scrub::{ACCOUNT, HOME, HOST, Machine, SECRET, Scrubber, Summary, USER};

use gargouille_model::agent::{PromptContent, PromptSupport};
use gargouille_sandbox::{Command, SandboxProvider, SandboxSpec};

use crate::recording::{self, AgentInfo, Header, Kind, ROOT, Recording, VERSION};
use show::Show;

/// What to record.
#[derive(Debug, Clone)]
pub struct Options {
    /// The agent.
    pub agent: Command,
    /// What the recording covers, for its header.
    pub scenario: String,
    /// Where the session runs; a throwaway folder when `None`.
    pub folder: Option<PathBuf>,
    /// The agent's id of a session to resume (`session/resume`, when the agent advertises it)
    /// instead of opening a new one; it must have been opened in `folder`.
    pub resume: Option<String>,
}

/// The developer's lines.
#[derive(Debug)]
pub struct Input {
    lines: mpsc::UnboundedReceiver<String>,
    peeked: Option<String>,
}

impl Input {
    /// These lines, then the end of the input: for tests.
    pub fn lines<S: Into<String>>(lines: impl IntoIterator<Item = S>) -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        for line in lines {
            let _ = sender.send(line.into());
        }
        Self::new(receiver)
    }

    /// The standard input, read by a thread of its own.
    #[must_use]
    pub fn stdin() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in io::stdin().lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self::new(receiver)
    }

    fn new(lines: mpsc::UnboundedReceiver<String>) -> Self {
        Self { lines, peeked: None }
    }

    /// The next line, left for [`Input::next`]; `None` at the end.
    async fn peek(&mut self) -> Option<String> {
        if self.peeked.is_none() {
            self.peeked = self.lines.recv().await;
        }
        self.peeked.clone()
    }

    async fn next(&mut self) -> Option<String> {
        match self.peeked.take() {
            Some(line) => Some(line),
            None => self.lines.recv().await,
        }
    }
}

/// A session recorded, not scrubbed yet.
#[derive(Debug)]
pub struct Recorded {
    /// The recording; the session folder still written as is.
    pub recording: Recording,
    /// The session folder.
    pub root: PathBuf,
    /// What the agent wrote that was not JSON-RPC: passed on, not recorded.
    pub skipped: Vec<String>,
}

/// Records a session with `options.agent`, run in a folder of `host`'s and driven by `input`; what happens is printed to `out`.
/// The recording is returned as is: [`Scrubber`] it before writing it.
///
/// # Errors
///
/// When the agent does not start, initialise or open a session, or stops.
pub async fn record(
    options: &Options,
    host: &dyn SandboxProvider,
    input: Input,
    out: &mut (dyn Write + Send),
) -> io::Result<Recorded> {
    let (folder, throwaway) = match &options.folder {
        Some(folder) => (std::path::absolute(folder)?, false),
        None => (throwaway_folder()?, true),
    };
    let mut show = Show::new(out);
    show.line(&format!("[folder] {}", folder.display()))?;
    let result = run_agent(options, host, &folder, input, show).await;
    if throwaway {
        let _ = std::fs::remove_dir_all(&folder);
    }
    let (agent, lines, skipped) = result?;
    Ok(Recorded {
        recording: Recording {
            header: Header {
                version: VERSION,
                agent,
                scenario: options.scenario.clone(),
                root: ROOT.to_owned(),
            },
            lines,
        },
        root: folder,
        skipped,
    })
}

/// Records a session at a terminal, then writes it to `path`, scrubbed of the session folder,
/// what identifies `machine` and tokens, and prints what was scrubbed for the developer's review.
///
/// # Errors
///
/// As [`record`], and when the recording cannot be written.
pub fn run(options: &Options, host: &dyn SandboxProvider, path: &Path, machine: &Machine) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let mut stdout = io::stdout();
    let recorded = runtime.block_on(record(options, host, Input::stdin(), &mut stdout))?;
    let mut recording = recorded.recording;
    let summary = Scrubber::new(&recorded.root, machine).scrub(&mut recording);
    std::fs::write(path, recording.to_jsonl())?;
    println!(
        "\n{} messages written to {}\n\nscrubbed:\n{summary}",
        recording.lines.len(),
        path.display()
    );
    for line in &recorded.skipped {
        println!("not JSON-RPC, not recorded: {line}");
    }
    println!("read the whole recording before committing it: the repository is public");
    Ok(())
}

type Tape = (AgentInfo, Vec<recording::Line>, Vec<String>);

async fn run_agent(
    options: &Options,
    host: &dyn SandboxProvider,
    folder: &Path,
    input: Input,
    show: Show<'_>,
) -> io::Result<Tape> {
    let agent = &options.agent;
    let sandbox = host.create(&SandboxSpec::in_folder(folder.to_owned())).await;
    let mut command = agent.clone();
    // A relative path is the developer's, not the session folder's.
    if Path::new(&agent.program).components().count() > 1 {
        command.program = std::path::absolute(&agent.program)?.to_string_lossy().into_owned();
    }
    let process = sandbox.map_err(io::Error::other)?.exec(command).await;
    let process = process.map_err(io::Error::other)?;
    tokio::spawn(async move {
        let mut lines = BufReader::new(process.stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("[agent stderr] {line}");
        }
    });
    let tape = tee::Tape::new();
    let tee = tee::tee(process.stdout, process.stdin, &tape);
    let mut client = Client {
        incoming: BufReader::new(tee.reader).lines(),
        writer: tee.writer,
        next_id: 0,
        show,
        input,
        session: String::new(),
        config: Vec::new(),
        prompt: PromptSupport::default(),
        attached: Vec::new(),
        v2: false,
    };
    let result = client.converse(agent, folder, options.resume.as_deref()).await;
    // The agent's input closes; what it still sends is shown until it ends.
    let _ = client.writer.shutdown().await;
    let ((), stopped) = tokio::join!(client.drain(), process.running.stop());
    let _ = tee.done.await;
    let agent = result?;
    stopped.map_err(io::Error::other)?;
    let (lines, skipped) = tape.take();
    Ok((agent, lines, skipped))
}

/// A throwaway session folder: placeholder files, committed in a new git repository.
fn throwaway_folder() -> io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_default(|elapsed| elapsed.subsec_nanos());
    let folder = std::env::temp_dir().join(format!("gargouille-record-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(folder.join("src"))?;
    std::fs::write(
        folder.join("README.md"),
        "# Sample\n\nA placeholder project for recording sessions with coding agents.\n",
    )?;
    std::fs::write(
        folder.join("Cargo.toml"),
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    std::fs::write(
        folder.join("src/main.rs"),
        "fn main() {\n    println!(\"Hello, world!\");\n}\n",
    )?;
    // A placeholder identity: the developer's own must not reach the recording.
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(["-c", "user.name=Sample", "-c", "user.email=sample@example.invalid"])
            .args(["-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(&folder)
            .output()
            .is_ok_and(|output| output.status.success())
    };
    if !(git(&["init", "--quiet"]) && git(&["add", "."]) && git(&["commit", "--quiet", "-m", "Sample"])) {
        eprintln!("warning: the session folder is not a git repository (is git installed?)");
    }
    Ok(folder)
}

/// The recorder's side of the conversation.
struct Client<'a> {
    incoming: Lines<BufReader<ReadHalf<DuplexStream>>>,
    writer: WriteHalf<DuplexStream>,
    next_id: u64,
    show: Show<'a>,
    input: Input,
    /// The session, once open.
    session: String,
    /// Its config options, as last sent.
    config: Vec<Value>,
    /// What the agent takes in a prompt beyond text and resource links.
    prompt: PromptSupport,
    /// What goes with the next prompt, after its text.
    attached: Vec<PromptContent>,
    /// The agent speaks v2.
    v2: bool,
}

/// What the recorder takes, besides prompts.
const COMMANDS: &str = ":cancel, :set <config id> <value>, :image <file> [MIME type], :link <uri> <name>, :cancel-tool <tool call id>, :cancel-terminal <terminal id>, :quit";

/// An image's MIME type, from its file's extension.
fn image_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// `:image`'s arguments: the file, and the MIME type given after it, if any. The last word is a
/// MIME type only when it is an image's (`image/<subtype>`, token characters only): else it is
/// part of the file's path, which may hold spaces.
fn image_arguments(arguments: &str) -> (&str, Option<&str>) {
    let arguments = arguments.trim();
    match arguments.rsplit_once(' ') {
        Some((path, mime)) if is_image_type(mime) => (path.trim(), Some(mime)),
        _ => (arguments, None),
    }
}

/// `mime` is `image/<subtype>`, its subtype of token characters only (no further `/`).
fn is_image_type(mime: &str) -> bool {
    mime.split_once('/').is_some_and(|(kind, subtype)| {
        kind.eq_ignore_ascii_case("image")
            && !subtype.is_empty()
            && subtype
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
    })
}

/// A response: its result, or its error.
type Answer = Result<Value, Value>;

impl Client<'_> {
    /// Initialises, opens a session in `folder` (or resumes `resume`), then follows the input until `:quit` or its end.
    async fn converse(&mut self, agent: &Command, folder: &Path, resume: Option<&str>) -> io::Result<AgentInfo> {
        let (info, can_close, can_resume) = self.initialize(agent).await?;
        match resume {
            Some(session) if can_resume => self.resume(session, folder).await?,
            Some(_) => return Err(io::Error::other("the agent does not resume sessions")),
            None => self.open(folder).await?,
        }
        while let Some(line) = self.idle().await? {
            let line = line.trim_end_matches(['\r', '\n']);
            match line.trim() {
                "" => {}
                ":quit" => break,
                ":cancel" => self.show.line("no turn to cancel")?,
                command if command.starts_with(":set ") => self.set_config_option(&command[":set ".len()..]).await?,
                command if command.starts_with(":image ") => self.attach_image(&command[":image ".len()..])?,
                command if command.starts_with(":link ") => self.attach_link(&command[":link ".len()..])?,
                command if command.starts_with(":cancel-tool ") => {
                    self.cancel_item("tool_call/cancel", "toolCallId", &command[":cancel-tool ".len()..])
                        .await?;
                }
                command if command.starts_with(":cancel-terminal ") => {
                    self.cancel_item("terminal/cancel", "terminalId", &command[":cancel-terminal ".len()..])
                        .await?;
                }
                command if command.starts_with(':') => {
                    self.show.line(COMMANDS)?;
                }
                _ => {
                    let mut content = vec![PromptContent::Text(line.to_owned())];
                    content.append(&mut self.attached);
                    // As Gargouille builds it, in the version spoken.
                    let prompt = if self.v2 {
                        crate::v2::prompt_blocks(self.prompt, &content).map(|blocks| {
                            to_value(&agent_client_protocol::v2::schema::PromptRequest::new(
                                self.session.clone(),
                                blocks,
                            ))
                        })
                    } else {
                        crate::v1::prompt_blocks(self.prompt, &content)
                            .map(|blocks| to_value(&PromptRequest::new(self.session.clone(), blocks)))
                    };
                    let prompt = match prompt {
                        Ok(prompt) => prompt,
                        Err(refused) => {
                            self.show.line(&format!("[not sent] {refused}"))?;
                            continue;
                        }
                    };
                    if self.v2 {
                        self.turn(prompt).await?;
                    } else {
                        match self.call("session/prompt", prompt, true).await? {
                            Ok(answer) => self.show.line(&format!("[end] {}", answer["stopReason"]))?,
                            Err(error) => self.show.line(&format!("[error] {error}"))?,
                        }
                    }
                }
            }
        }
        if can_close {
            let close = CloseSessionRequest::new(self.session.clone());
            if let Err(error) = self.call("session/close", to_value(&close), false).await? {
                self.show.line(&format!("[error] session/close: {error}"))?;
            }
        }
        Ok(info)
    }

    /// `initialize` asking for v2, as Gargouille does; again in v1 when the agent answers 1: the
    /// agent, and whether it closes and resumes sessions.
    async fn initialize(&mut self, agent: &Command) -> io::Result<(AgentInfo, bool, bool)> {
        let initialized = self
            .call("initialize", to_value(&crate::v2::initialize()), false)
            .await?
            .map_err(|error| refused("initialize", &error))?;
        if initialized["protocolVersion"] == json!(2) {
            let agent = self.initialized_v2(agent, &initialized)?;
            self.sign_in_and_providers(&initialized).await?;
            return Ok(agent);
        }
        if initialized["protocolVersion"] != json!(1) {
            return Err(io::Error::other(format!(
                "the agent answered ACP version {}: Gargouille speaks 2, and 1 as deprecated",
                initialized["protocolVersion"]
            )));
        }
        self.show
            .line("[agent] speaks ACP v1 (deprecated): asked again in v1")?;
        let initialize = InitializeRequest::new(ProtocolVersion::V1)
            .client_info(Implementation::new("gargouille", env!("CARGO_PKG_VERSION")).title("Gargouille"))
            .client_capabilities(
                ClientCapabilities::new()
                    .plan(PlanCapabilities::new())
                    .elicitation(ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()))
                    .subagents(SubagentCapabilities::new())
                    .session(
                        ClientSessionCapabilities::new()
                            .notices(NoticeCapabilities::new())
                            .compaction(CompactionCapabilities::new())
                            .config_options(
                                SessionConfigOptionsCapabilities::new().boolean(BooleanConfigOptionCapabilities::new()),
                            ),
                    ),
            );
        let initialized = self
            .call("initialize", to_value(&initialize), false)
            .await?
            .map_err(|error| refused("initialize", &error))?;
        let field = |pointer: &str| initialized.pointer(pointer).and_then(Value::as_str).map(str::to_owned);
        let info = AgentInfo {
            name: field("/agentInfo/name").unwrap_or_else(|| {
                let program = Path::new(&agent.program).file_stem().unwrap_or_default();
                program.to_string_lossy().into_owned()
            }),
            version: field("/agentInfo/version").unwrap_or_else(|| "unknown".to_owned()),
        };
        self.show.line(&format!(
            "[agent] {} {}, protocol {}\n[capabilities] {}",
            info.name,
            info.version,
            initialized["protocolVersion"],
            initialized.get("agentCapabilities").unwrap_or(&Value::Null)
        ))?;
        if let Some(methods) = initialized.get("authMethods").filter(|methods| methods != &&json!([])) {
            self.show.line(&format!("[auth methods] {methods}"))?;
        }
        if initialized["protocolVersion"] != json!(1) {
            return Err(io::Error::other("the agent does not speak ACP version 1"));
        }
        let advertised = |what: &str| {
            initialized
                .pointer(&format!("/agentCapabilities/sessionCapabilities/{what}"))
                .is_some_and(|capability| !capability.is_null())
        };
        let takes = |what: &str| {
            initialized
                .pointer(&format!("/agentCapabilities/promptCapabilities/{what}"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        self.prompt = PromptSupport {
            image: takes("image"),
            audio: takes("audio"),
            embedded_context: takes("embeddedContext"),
        };
        Ok((info, advertised("close"), advertised("resume")))
    }

    /// The agent answered v2: listing, resuming and closing come with `session`.
    fn initialized_v2(&mut self, agent: &Command, initialized: &Value) -> io::Result<(AgentInfo, bool, bool)> {
        self.v2 = true;
        let field = |pointer: &str| initialized.pointer(pointer).and_then(Value::as_str).map(str::to_owned);
        let info = AgentInfo {
            name: field("/info/name").unwrap_or_else(|| {
                let program = Path::new(&agent.program).file_stem().unwrap_or_default();
                program.to_string_lossy().into_owned()
            }),
            version: field("/info/version").unwrap_or_else(|| "unknown".to_owned()),
        };
        self.show.line(&format!(
            "[agent] {} {}, protocol 2\n[capabilities] {}",
            info.name,
            info.version,
            initialized.get("capabilities").unwrap_or(&Value::Null)
        ))?;
        if let Some(methods) = initialized.get("authMethods").filter(|methods| methods != &&json!([])) {
            self.show.line(&format!("[auth methods] {methods}"))?;
        }
        let takes = |what: &str| {
            initialized
                .pointer(&format!("/capabilities/session/prompt/{what}"))
                .is_some_and(|marker| !marker.is_null())
        };
        self.prompt = PromptSupport {
            image: takes("image"),
            audio: takes("audio"),
            embedded_context: takes("embeddedContext"),
        };
        let sessions = initialized
            .pointer("/capabilities/session")
            .is_some_and(|session| !session.is_null());
        Ok((info, sessions, sessions))
    }

    /// The agent's sign-in state and LLM providers, each when advertised, as Gargouille asks them
    /// after `initialize` (v2): shown without who the accounts belong to.
    async fn sign_in_and_providers(&mut self, initialized: &Value) -> io::Result<()> {
        let advertised = |pointer: &str| initialized.pointer(pointer).is_some_and(|marker| !marker.is_null());
        if advertised("/capabilities/auth/status") {
            let request = agent_client_protocol::v2::schema::AuthStatusRequest::new();
            match self.call("auth/status", to_value(&request), false).await? {
                Ok(status) => self
                    .show
                    .line(&format!("[sign-in] {} {:?}", status["state"], labels(&status)))?,
                Err(error) => self.show.line(&format!("[error] auth/status: {error}"))?,
            }
        }
        if advertised("/capabilities/providers") {
            let request = agent_client_protocol::v2::schema::ListProvidersRequest::new();
            match self.call("providers/list", to_value(&request), false).await? {
                Ok(listed) => self.show.line(&format!("[providers] {}", listed["providers"]))?,
                Err(error) => self.show.line(&format!("[error] providers/list: {error}"))?,
            }
        }
        Ok(())
    }

    /// A v2 prompt: answered once inserted; the turn ends with the session's `idle` state (once
    /// the agent told the work running, or answered). A `:cancel` line cancels it meanwhile.
    async fn turn(&mut self, prompt: Value) -> io::Result<()> {
        let id = json!(self.next_id);
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": prompt }))
            .await?;
        let (mut answered, mut started, mut watching) = (false, false, true);
        loop {
            tokio::select! {
                line = self.incoming.next_line() => {
                    let message = message(line?)?;
                    if recording::kind(&message) == Kind::Response && message["id"] == id {
                        if let Some(error) = message.get("error") {
                            return self.show.line(&format!("[error] {error}"));
                        }
                        answered = true;
                        continue;
                    }
                    let state = (message["method"] == "session/update"
                        && message["params"]["sessionId"] == self.session.as_str()
                        && message["params"]["update"]["sessionUpdate"] == "state_update")
                        .then(|| message["params"]["update"].clone());
                    if self.dispatch(message).await? {
                        watching = true;
                    }
                    match state.as_ref().and_then(|state| state["state"].as_str()) {
                        Some("running" | "requires_action") => started = true,
                        Some("idle") if started || answered => {
                            let state = state.unwrap_or_default();
                            return self.show.line(&format!("[end] {}", state["stopReason"]));
                        }
                        _ => {}
                    }
                }
                line = self.input.peek(), if watching => {
                    if line.as_deref().map(str::trim) == Some(":cancel") {
                        self.input.next().await;
                        let cancel = CancelNotification::new(self.session.clone());
                        self.send(&json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": to_value(&cancel) }))
                            .await?;
                        self.show.line("[cancel]")?;
                    } else {
                        watching = false;
                    }
                }
            }
        }
    }

    /// `session/new` in `folder`.
    async fn open(&mut self, folder: &Path) -> io::Result<()> {
        let request = if self.v2 {
            to_value(&agent_client_protocol::v2::schema::NewSessionRequest::new(folder))
        } else {
            to_value(&NewSessionRequest::new(folder))
        };
        let session = self
            .call("session/new", request, false)
            .await?
            .map_err(|error| refused("session/new", &error))?;
        session["sessionId"]
            .as_str()
            .unwrap_or_default()
            .clone_into(&mut self.session);
        self.show.line(&format!("[session] {}", self.session))?;
        self.set_config(&session)?;
        if let Some(modes) = session.get("modes").filter(|modes| !modes.is_null()) {
            self.show.line(&format!("[modes] {modes}"))?;
        }
        self.show.line(&format!("a line is a prompt; {COMMANDS}"))
    }

    /// `session/resume` of `session` in `folder`, as Gargouille sends it without directories or a
    /// system prompt.
    async fn resume(&mut self, session: &str, folder: &Path) -> io::Result<()> {
        let request = if self.v2 {
            to_value(&agent_client_protocol::v2::schema::ResumeSessionRequest::new(
                session.to_owned(),
                folder,
            ))
        } else {
            to_value(&ResumeSessionRequest::new(session.to_owned(), folder))
        };
        let resumed = self
            .call("session/resume", request, false)
            .await?
            .map_err(|error| refused("session/resume", &error))?;
        session.clone_into(&mut self.session);
        self.show.line(&format!("[session] {} (resumed)", self.session))?;
        self.set_config(&resumed)?;
        self.show.line(&format!("a line is a prompt; {COMMANDS}"))
    }

    /// Waits for the next line, showing what the agent sends meanwhile; `None` at the end.
    async fn idle(&mut self) -> io::Result<Option<String>> {
        self.show.ask("> ")?;
        loop {
            tokio::select! {
                line = self.incoming.next_line() => {
                    let message = message(line?)?;
                    if self.dispatch(message).await? {
                        self.show.ask("> ")?;
                    }
                }
                line = self.input.next() => return Ok(line),
            }
        }
    }

    /// `:cancel-tool <id>` and `:cancel-terminal <id>` (ACP v2 only): `tool_call/cancel` or
    /// `terminal/cancel` for the item `id` of the session, as Gargouille sends it (the recorder
    /// does not check that it allows it: the agent's refusal is recorded too).
    async fn cancel_item(&mut self, method: &str, field: &str, id: &str) -> io::Result<()> {
        if !self.v2 {
            return self.show.line(&format!("[not sent] {method}: ACP v2 only"));
        }
        let mut params = json!({ "sessionId": self.session });
        params[field] = json!(id.trim());
        match self.call(method, params, false).await? {
            Ok(_) => self.show.line(&format!("[{method}] accepted")),
            Err(error) => self.show.line(&format!("[{method}] {error}")),
        }
    }

    /// `:image <file> [MIME type]`: the image goes with the next prompt.
    fn attach_image(&mut self, arguments: &str) -> io::Result<()> {
        let (path, given) = image_arguments(arguments);
        let Some(mime_type) = given
            .map(str::to_owned)
            .or_else(|| image_type(Path::new(path)).map(str::to_owned))
        else {
            return self.show.line(":image <file> <MIME type>: which type of image is it?");
        };
        match std::fs::read(path) {
            Ok(data) => {
                self.show
                    .line(&format!("[attached] {path}: {mime_type}, {} bytes", data.len()))?;
                self.attached.push(PromptContent::Image {
                    data: data.into(),
                    mime_type,
                    uri: None,
                });
                Ok(())
            }
            Err(error) => self.show.line(&format!("cannot read {path}: {error}")),
        }
    }

    /// `:link <uri> <name>`: the resource link goes with the next prompt.
    fn attach_link(&mut self, arguments: &str) -> io::Result<()> {
        let Some((uri, name)) = arguments.trim().split_once(' ') else {
            return self.show.line(":link <uri> <name>");
        };
        self.show.line(&format!("[attached] {uri}"))?;
        self.attached.push(PromptContent::ResourceLink {
            uri: uri.to_owned(),
            name: name.trim().to_owned(),
            mime_type: None,
            title: None,
            description: None,
            size: None,
        });
        Ok(())
    }

    /// `:set <config id> <value>`: a boolean option takes `true` or `false`.
    async fn set_config_option(&mut self, arguments: &str) -> io::Result<()> {
        let Some((id, value)) = arguments.trim().split_once(' ') else {
            return self.show.line(":set <config id> <value>");
        };
        let value = value.trim();
        let boolean = self
            .config
            .iter()
            .any(|option| (option["id"] == id || option["configId"] == id) && option["type"] == "boolean");
        let value = if boolean {
            match value {
                "true" => SessionConfigOptionValue::boolean(true),
                "false" => SessionConfigOptionValue::boolean(false),
                _ => return self.show.line(&format!("{id} is a boolean: true or false")),
            }
        } else {
            SessionConfigOptionValue::value_id(value.to_owned())
        };
        let request = if self.v2 {
            use agent_client_protocol::v2::schema as v2;
            let value = match (value.as_bool(), value.as_value_id()) {
                (Some(value), _) => v2::SessionConfigOptionValue::boolean(value),
                (None, Some(id)) => v2::SessionConfigOptionValue::id(id.0.to_string()),
                (None, None) => return self.show.line(&format!("{id}: a value of an unknown type")),
            };
            to_value(&v2::SetSessionConfigOptionRequest::new(
                self.session.clone(),
                id.to_owned(),
                value,
            ))
        } else {
            to_value(&SetSessionConfigOptionRequest::new(
                self.session.clone(),
                id.to_owned(),
                value,
            ))
        };
        match self.call("session/set_config_option", request, false).await? {
            Ok(answer) => self.set_config(&answer),
            Err(error) => self.show.line(&format!("[error] {error}")),
        }
    }

    /// Keeps and shows the config options of `answer`, when it has some.
    fn set_config(&mut self, answer: &Value) -> io::Result<()> {
        if let Some(options) = answer.get("configOptions").and_then(Value::as_array) {
            self.config.clone_from(options);
            self.show.config_options(options)?;
        }
        Ok(())
    }

    /// Sends a request and waits for its answer, handling what the agent sends meanwhile. While a
    /// `cancellable` request runs, a `:cancel` line cancels the turn.
    async fn call(&mut self, method: &str, params: Value, cancellable: bool) -> io::Result<Answer> {
        let id = json!(self.next_id);
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await?;
        let mut watching = cancellable;
        loop {
            tokio::select! {
                line = self.incoming.next_line() => {
                    let message = message(line?)?;
                    if recording::kind(&message) == Kind::Response && message["id"] == id {
                        return Ok(match message.get("error") {
                            Some(error) => Err(error.clone()),
                            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                        });
                    }
                    // A request may have read lines: look again.
                    if self.dispatch(message).await? {
                        watching = cancellable;
                    }
                }
                line = self.input.peek(), if watching => {
                    if line.as_deref().map(str::trim) == Some(":cancel") {
                        self.input.next().await;
                        let cancel = CancelNotification::new(self.session.clone());
                        self.send(&json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": to_value(&cancel) }))
                            .await?;
                        self.show.line("[cancel]")?;
                    } else {
                        // Waits for the end of the turn.
                        watching = false;
                    }
                }
            }
        }
    }

    /// Shows a notification, answers a request. Whether it was a request.
    async fn dispatch(&mut self, message: Value) -> io::Result<bool> {
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match recording::kind(&message) {
            Kind::Notification if method == "session/update" => self.show.update(&params["update"])?,
            Kind::Notification if method == "auth/status_update" => {
                self.show
                    .line(&format!("[sign-in] {} {:?}", params["state"], labels(&params)))?;
            }
            Kind::Notification => self.show.line(&format!("[{method}] {params}"))?,
            Kind::Response => self.show.line(&format!("[a response to no request] {message}"))?,
            Kind::Request => {
                let answer = match method {
                    "session/request_permission" => Ok(self.permission(&params).await?),
                    "elicitation/create" => self.elicitation(&params).await?,
                    _ => {
                        self.show.line(&format!("[{method}] not supported: method not found"))?;
                        Err(to_value(&agent_client_protocol::v1::schema::Error::method_not_found()))
                    }
                };
                let mut response = json!({ "jsonrpc": "2.0", "id": message["id"] });
                match answer {
                    Ok(result) => response["result"] = result,
                    Err(error) => response["error"] = error,
                }
                self.send(&response).await?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `session/request_permission`: the developer picks an option, or `c`.
    async fn permission(&mut self, params: &Value) -> io::Result<Value> {
        // v1: the tool call; v2: the request's own words, its subject.
        let call = params
            .get("toolCall")
            .or_else(|| params.pointer("/subject/toolCall"))
            .unwrap_or(&Value::Null);
        let title = params
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| call.get("title").and_then(Value::as_str))
            .or_else(|| call.get("toolCallId").and_then(Value::as_str))
            .or_else(|| params.pointer("/subject/command").and_then(Value::as_str))
            .unwrap_or_default();
        let options = params
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut lines = vec![format!("[permission] {title}")];
        for (number, option) in options.iter().enumerate() {
            lines.push(format!(
                "  {}. {} ({}, {})",
                number + 1,
                option["name"].as_str().unwrap_or_default(),
                option["optionId"].as_str().unwrap_or_default(),
                option["kind"].as_str().unwrap_or_default()
            ));
        }
        lines.push("  c. cancelled".to_owned());
        self.show.line(&lines.join("\n"))?;
        let outcome = loop {
            self.show.ask("choice> ")?;
            let Some(line) = self.input.next().await else {
                break None;
            };
            let choice = line.trim();
            if choice == "c" {
                break None;
            }
            let picked = choice
                .parse::<usize>()
                .ok()
                .and_then(|number| options.get(number.checked_sub(1)?))
                .or_else(|| options.iter().find(|option| option["optionId"] == choice));
            if let Some(option) = picked {
                break Some(option["optionId"].as_str().unwrap_or_default().to_owned());
            }
            self.show.line(&format!("a number from 1 to {}, or c", options.len()))?;
        };
        self.show.line(&format!(
            "[permission] {}",
            outcome
                .as_deref()
                .map_or("cancelled".to_owned(), |id| format!("selected {id}"))
        ))?;
        // The same shape in v1 and v2.
        let outcome = match outcome {
            Some(id) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)),
            None => RequestPermissionOutcome::Cancelled,
        };
        Ok(to_value(&RequestPermissionResponse::new(outcome)))
    }

    /// `elicitation/create`: a form is filled field by field. Another mode (URL) is not
    /// advertised: refused with `-32602`, as the connection does.
    async fn elicitation(&mut self, params: &Value) -> io::Result<Answer> {
        let message = params["message"].as_str().unwrap_or_default();
        if params["mode"].as_str() != Some("form") {
            self.show.line(&format!(
                "[question] mode {} not supported: refused (-32602)",
                params["mode"]
            ))?;
            return Ok(Err(to_value(
                &agent_client_protocol::v1::schema::Error::invalid_params(),
            )));
        }
        self.show.line(&format!("[question] {message}"))?;
        let action = self.form(&params["requestedSchema"]).await?;
        let shown = match &action {
            ElicitationAction::Accept(_) => "accepted",
            ElicitationAction::Decline => "declined",
            _ => "cancelled",
        };
        self.show.line(&format!("[question] {shown}"))?;
        Ok(Ok(to_value(&CreateElicitationResponse::new(action))))
    }

    async fn form(&mut self, schema: &Value) -> io::Result<ElicitationAction> {
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .map_or_default(|names| names.iter().filter_map(Value::as_str).collect());
        let empty = serde_json::Map::new();
        let fields = schema.get("properties").and_then(Value::as_object).unwrap_or(&empty);
        let mut content = BTreeMap::new();
        for (name, field) in fields {
            let kind = field["type"].as_str().unwrap_or("string");
            let choices = choices(field);
            let mut line = format!("  {name} ({kind}");
            if required.contains(&name.as_str()) {
                line.push_str(", required");
            }
            line.push(')');
            for (label, value) in [("", field.get("title")), (" — ", field.get("description"))] {
                if let Some(text) = value.and_then(Value::as_str) {
                    line = format!("{line}{}{text}", if label.is_empty() { ": " } else { label });
                }
            }
            if let Some(default) = field.get("default") {
                line = format!("{line} [default {default}]");
            }
            if !choices.is_empty() {
                line = format!("{line} [one of: {}]", choices.join(", "));
            }
            self.show.line(&line)?;
            let value = loop {
                self.show.ask(&format!("{name}> "))?;
                let Some(answer) = self.input.next().await else {
                    return Ok(ElicitationAction::Cancel);
                };
                match answer.trim() {
                    ":decline" => return Ok(ElicitationAction::Decline),
                    ":cancel" => return Ok(ElicitationAction::Cancel),
                    "" => break field.get("default").cloned(),
                    answer => match parse(kind, answer, &choices) {
                        Ok(value) => break Some(value),
                        Err(hint) => self.show.line(&hint)?,
                    },
                }
            };
            if let Some(value) = value.and_then(|value| serde_json::from_value::<ElicitationContentValue>(value).ok()) {
                content.insert(name.clone(), value);
            }
        }
        Ok(ElicitationAction::Accept(
            ElicitationAcceptAction::new().content(content),
        ))
    }

    /// What the agent still sends after the end, shown, until it stops.
    async fn drain(&mut self) {
        while let Ok(Some(line)) = self.incoming.next_line().await {
            if let Ok(message) = serde_json::from_str::<Value>(&line)
                && message["method"] == "session/update"
            {
                let _ = self.show.update(&message["params"]["update"]);
            }
        }
    }

    async fn send(&mut self, message: &Value) -> io::Result<()> {
        self.writer.write_all(format!("{message}\n").as_bytes()).await?;
        self.writer.flush().await
    }
}

/// A line from the agent, as JSON; the end of its output is an error.
fn message(line: Option<String>) -> io::Result<Value> {
    let line = line.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the agent stopped"))?;
    Ok(serde_json::from_str(&line).unwrap_or(Value::String(line)))
}

/// The labels of the accounts of a sign-in state: who they belong to is not shown.
fn labels(status: &Value) -> Vec<&str> {
    status["accounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|account| account["label"].as_str())
        .collect()
}

fn to_value(value: &impl serde::Serialize) -> Value {
    // The SDK's types serialise to plain JSON.
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn refused(method: &str, error: &Value) -> io::Error {
    io::Error::other(format!("the agent refused {method}: {error}"))
}

/// The values a form field takes, when it lists them (`enum`, or `oneOf` with `const`).
fn choices(field: &Value) -> Vec<String> {
    let listed = field
        .get("enum")
        .or_else(|| field.pointer("/items/enum"))
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_str).map(str::to_owned).collect());
    listed.unwrap_or_else(|| {
        field
            .get("oneOf")
            .or_else(|| field.pointer("/items/anyOf"))
            .and_then(Value::as_array)
            .map_or_default(|values| {
                values
                    .iter()
                    .filter_map(|value| value["const"].as_str().map(str::to_owned))
                    .collect()
            })
    })
}

/// A field's value from the developer's answer, or a hint.
fn parse(kind: &str, answer: &str, choices: &[String]) -> Result<Value, String> {
    let chosen = |value: &str| choices.is_empty() || choices.iter().any(|choice| choice == value);
    match kind {
        "boolean" => match answer {
            "true" | "yes" | "y" => Ok(json!(true)),
            "false" | "no" | "n" => Ok(json!(false)),
            _ => Err("true or false".to_owned()),
        },
        "integer" => answer
            .parse::<i64>()
            .map(|n| json!(n))
            .map_err(|_| "an integer".to_owned()),
        "number" => answer
            .parse::<f64>()
            .map(|n| json!(n))
            .map_err(|_| "a number".to_owned()),
        "array" => {
            let values: Vec<&str> = answer
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .collect();
            if values.iter().all(|value| chosen(value)) {
                Ok(json!(values))
            } else {
                Err(format!("comma-separated, from: {}", choices.join(", ")))
            }
        }
        _ if chosen(answer) => Ok(json!(answer)),
        _ => Err(format!("one of: {}", choices.join(", "))),
    }
}

#[cfg(test)]
mod tests {
    use super::image_arguments;

    #[test]
    fn an_image_is_a_path_with_spaces_or_not_then_maybe_its_mime_type() {
        assert_eq!(image_arguments(" /tmp/pic.png "), ("/tmp/pic.png", None));
        assert_eq!(image_arguments("/tmp/pic image/png"), ("/tmp/pic", Some("image/png")));
        assert_eq!(
            image_arguments("/tmp/my folder/pic.png"),
            ("/tmp/my folder/pic.png", None)
        );
        assert_eq!(
            image_arguments("/tmp/my folder/pic  image/svg+xml"),
            ("/tmp/my folder/pic", Some("image/svg+xml"))
        );
        // Not an image's MIME type: part of the path.
        assert_eq!(image_arguments("/tmp/a text/plain"), ("/tmp/a text/plain", None));
        assert_eq!(image_arguments("/tmp/a image/png/x"), ("/tmp/a image/png/x", None));
        assert_eq!(image_arguments("/tmp/a image/"), ("/tmp/a image/", None));
    }
}
