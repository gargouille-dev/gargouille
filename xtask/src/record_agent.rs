//! `cargo xtask record-agent`: a session with a real agent, recorded for the replay in tests
//! (docs/testing/agent-recordings.md). Run by hand, with the developer's own login; never in CI.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use gargouille_agent::recorder::{self, Machine, Options};
use gargouille_platform::{ProgramPath, Programs};
use gargouille_sandbox::Command;
use gargouille_sandbox_host::HostProvider;

const USAGE: &str = "cargo xtask record-agent --out <file> --scenario <name> [--folder <dir>] [--resume <session id>] -- <agent command> [args]";

/// Parses `--out <file> --scenario <name> [--folder <dir>] [--resume <session id>] -- <command>
/// [args]`, records the
/// session and writes it, scrubbed.
pub fn record_agent(args: &[&str]) -> Result<()> {
    let (options, command) = args
        .iter()
        .position(|arg| *arg == "--")
        .map(|at| (&args[..at], &args[at + 1..]))
        .with_context(|| format!("no agent command: {USAGE}"))?;
    let Some((program, agent_args)) = command.split_first() else {
        bail!("no agent command: {USAGE}");
    };
    let (mut out, mut scenario, mut folder, mut resume) = (None, None, None, None);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        let value = options
            .next()
            .with_context(|| format!("{option} needs a value: {USAGE}"))?;
        match *option {
            "--out" => out = Some(PathBuf::from(value)),
            "--scenario" => scenario = Some((*value).to_owned()),
            "--folder" => folder = Some(PathBuf::from(value)),
            "--resume" => resume = Some((*value).to_owned()),
            other => bail!("unknown option {other}: {USAGE}"),
        }
    }
    let out = out.with_context(|| format!("no --out: {USAGE}"))?;
    let options = Options {
        agent: Command::new(*program, agent_args.iter().copied()),
        scenario: scenario.with_context(|| format!("no --scenario: {USAGE}"))?,
        folder,
        resume,
    };
    let host = HostProvider::new(Programs::fixed(ProgramPath::from_env()));
    recorder::run(&options, &host, &out, &this_machine()).with_context(|| format!("recording {}", out.display()))
}

/// The home directory, the user name (the home directory's name) and the host name: scrubbed
/// from the recording.
fn this_machine() -> Machine {
    let home = std::env::home_dir();
    let user = home
        .as_deref()
        .and_then(std::path::Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    // `hostname` is on Linux, macOS and Windows.
    let host = std::process::Command::new("hostname")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|host| !host.is_empty());
    Machine { home, user, host }
}
