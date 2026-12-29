//! This machine's folders pass the conformance suite, and give a program the environment of the
//! user's terminal. Windows has no `sh`: the checks that run nothing.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use gargouille_platform::{ProgramPath, Programs};
#[cfg(unix)]
use gargouille_sandbox::Command;
use gargouille_sandbox::conformance::Fixture;
use gargouille_sandbox::{Error, SandboxId, SandboxProvider, SandboxSpec};
use gargouille_sandbox_host::HostProvider;
#[cfg(unix)]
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

#[cfg(unix)]
gargouille_sandbox::conformance!(Host::new());

#[cfg(not(unix))]
gargouille_sandbox::conformance!(Host::new();
    files_are_read_and_written
    a_file_too_large_is_not_read
    a_sandbox_is_found_again
    sandboxes_are_listed_by_their_labels
    a_sandbox_stopped_keeps_its_workspace
    a_sandbox_destroyed_is_gone_but_for_a_folder_given
    a_workspace_it_can_t_make_is_refused);

/// The `PATH` a program run with `env` has, programs being found on `path`.
#[cfg(unix)]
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

#[cfg(unix)]
#[tokio::test]
async fn a_program_starts_with_the_path_it_is_found_on_unless_given_its_own() {
    assert_eq!(path_given("/usr/bin:/its/own", Vec::new()).await, "/usr/bin:/its/own");
    let own = vec![("PATH".to_owned(), "/given".to_owned())];
    assert_eq!(path_given("/usr/bin", own).await, "/given");
}

#[cfg(unix)]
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

/// From the command's directory, never from this process's.
#[cfg(unix)]
#[tokio::test]
async fn a_relative_program_is_the_sandbox_s() {
    use std::os::unix::fs::PermissionsExt as _;

    let host = Host::new();
    let sandbox = host.provider().create(&host.spec()).await.unwrap();
    let script = b"#!/bin/sh\necho ran\n";
    sandbox.write("tools/tool".as_ref(), script).await.unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(sandbox.workdir().join("tools/tool"), executable).unwrap();

    for (program, dir) in [("tools/tool", None), ("./tool", Some("tools".into()))] {
        let command = Command {
            dir,
            ..Command::new(program, [""; 0])
        };
        let mut said = String::new();
        let mut process = sandbox.exec(command).await.unwrap();
        process.stdout.read_to_string(&mut said).await.unwrap();
        assert_eq!(said, "ran\n", "{program}");
    }
    let missing = sandbox.exec(Command::new("./tool", [""; 0])).await;
    assert!(matches!(missing, Err(Error::NoProgram(_))), "{missing:?}");
}

#[tokio::test]
async fn a_folder_given_from_here_is_found_again_from_anywhere() {
    let provider = Host::new().provider();
    // A folder of this crate, where its tests run.
    let sandbox = provider.create(&SandboxSpec::in_folder("src".into())).await.unwrap();
    assert!(sandbox.workdir().is_absolute(), "{}", sandbox.workdir().display());
    assert!(provider.attach(sandbox.id()).await.is_ok());
    let relative = provider.attach(&SandboxId::new("src")).await;
    assert!(matches!(relative, Err(Error::Gone(_))), "{relative:?}");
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
