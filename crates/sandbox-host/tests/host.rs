//! This machine's folders pass the conformance suite, where there is a `sh`, and give a program
//! the environment of the user's terminal.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gargouille_platform::{ProgramPath, Programs};
use gargouille_sandbox::conformance::Fixture;
use gargouille_sandbox::{Command, Error, SandboxProvider, SandboxSpec};
use gargouille_sandbox_host::HostProvider;
use tokio::io::AsyncReadExt as _;

/// This machine, with folders of the test's own, removed with it.
struct Host {
    root: PathBuf,
    made: AtomicU32,
}

impl Host {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "gargouille-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let root = std::env::temp_dir().join(name);
        std::fs::create_dir(&root).unwrap();
        Self {
            root,
            made: AtomicU32::new(0),
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Fixture for Host {
    fn provider(&self) -> Arc<dyn SandboxProvider> {
        Arc::new(HostProvider::new(Programs::fixed(ProgramPath::from_env())))
    }

    fn spec(&self) -> SandboxSpec {
        let folder = self.root.join(self.made.fetch_add(1, Ordering::Relaxed).to_string());
        std::fs::create_dir(&folder).unwrap();
        SandboxSpec::in_folder(folder)
    }
}

gargouille_sandbox::conformance!(Host::new());

/// The `PATH` a program run with `env` has, programs being found on `path`.
async fn path_given(path: &str, env: Vec<(String, String)>) -> String {
    let host = Host::new();
    let provider = HostProvider::new(Programs::fixed(ProgramPath::new(path, None)));
    let sandbox = provider.create(&host.spec()).await.unwrap();
    let command = Command {
        env,
        ..Command::new("/bin/sh", ["-c", "echo \"$PATH\""])
    };
    let mut process = sandbox.exec(command).await.unwrap();
    let mut said = String::new();
    process.stdout.read_to_string(&mut said).await.unwrap();
    said.trim().to_owned()
}

#[tokio::test]
async fn a_program_starts_with_the_path_it_is_found_on_unless_given_its_own() {
    assert_eq!(path_given("/usr/bin:/its/own", Vec::new()).await, "/usr/bin:/its/own");
    let own = vec![("PATH".to_owned(), "/given".to_owned())];
    assert_eq!(path_given("/usr/bin", own).await, "/given");
}

#[tokio::test]
async fn what_is_not_a_file_is_not_waited_for() {
    let host = Host::new();
    let sandbox = host.provider().create(&host.spec()).await.unwrap();
    let mut made = sandbox.exec(Command::new("mkfifo", ["pipe"])).await.unwrap();
    assert_eq!(made.running.ended().await.unwrap().code, Some(0));
    for path in ["pipe", "."] {
        let refused = sandbox.read(path.as_ref(), 16).await;
        assert!(matches!(refused, Err(Error::File { .. })), "{path}: {refused:?}");
    }
}

#[tokio::test]
async fn a_folder_gone_since_is_told_as_such() {
    let host = Host::new();
    let spec = host.spec();
    std::fs::remove_dir(spec.folder.as_ref().unwrap()).unwrap();
    let refused = host.provider().create(&spec).await;
    assert!(
        matches!(&refused, Err(Error::File { path, .. }) if Some(path) == spec.folder.as_ref()),
        "{refused:?}"
    );
}
