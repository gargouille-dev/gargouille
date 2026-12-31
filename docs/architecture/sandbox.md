# Sandboxes (`gargouille-sandbox`)

Read this to work on where a session runs, or to write a provider. The engine's side is [workspaces and git](engine-git.md) and [agent sessions](engine-agents.md); why it is so: [decision 0010](../decisions/0010-sandbox-providers.md).

`gargouille-sandbox` holds the abstraction alone. The engine depends on it and never on a provider; each provider is a crate of its own (`gargouille-sandbox-<name>`) that never depends on the engine; the binary chooses them (`cargo xtask check-deps`).

## What a provider answers for

| | What it is |
|---|---|
| `SandboxProvider` | A sandbox's life: `create`, `attach` (again, by its id), `list` (by its labels), `stop` and `start`, `destroy` |
| `Sandbox` | What is done inside one: `exec`, `read`, `write`, and where its workspace is (`workdir`) |
| `Process` | A command running there: its three streams, and its end (`Running`). An agent speaking ACP needs nothing more |
| `Capabilities` | What it can do, and whether it limits what a sandbox reaches (`egress_enforced`) |

- **Life and inside are apart.** A sandbox left by another run is destroyed by its id, without starting it to get at it.
- **It knows neither git nor a token.** The engine puts a repository in the workspace and takes commits out with git, run there as any command.
- **What it can't do is said, never pretended**: `Error::Unsupported`, and the capability is off. The engine reads capabilities, never a provider's name.
- **Stopped is not gone.** A stopped sandbox is found again (`attach`), and answers `Error::Stopped` until it is started; a destroyed one, `Error::Gone`.
- **A relative path is the workspace's**, a file's as a command's `dir`; a relative program is from that `dir`.
- **Labels** keep to what every provider takes: 63 ASCII letters, digits, `-`, `_` and `.` at most.
- **An id is the provider's**: the engine keeps it and never reads it.
- **A process stopped or dropped ends**: stopped, it has two seconds to end by itself once its input is closed, then is killed; dropped, it is killed at once.
- **Nothing outlives its sandbox**, whatever the provider. Stopping a sandbox ends all that runs there. Until then, what a process left running may stay: a provider may end it earlier, but none has to, so who wants a clean start stops the sandbox. Where sandboxes can't be stopped (`Capabilities::stops` is off: this machine), only the process can keep the promise: all it started ends with it.
- **A `Command` is no shell's**: arguments go as they are. Its variables may be secrets: `Debug` never prints their values.
- Errors say what failed in no provider's terms (`NoProgram`, `Gone`, `TooLarge`…); `Failed` is what the provider said, for the user.

## This machine (`gargouille-sandbox-host`)

Where sessions run. Nothing is isolated.

- A sandbox is a folder there already, made or chosen by the engine's [`workspace`](engine-git.md): its id is its path. None is listed, stopped or destroyed.
- A program is found on the login shell's `PATH` (`Programs`, shared with the app's settings) and starts with it, so an adapter's `#!/usr/bin/env node` finds its interpreter; a `PATH` of the command's own wins.
- A process leads its own process group (Unix) or is in a job object (Windows), so that those it starts end with it.

The app gives it to the engine (`EngineOptions::host`).

## OpenShell (`gargouille-sandbox-openshell`)

Sandboxes of an [OpenShell](https://github.com/ai-openshell/openshell) gateway, which runs them with Podman on a computer or in a Kubernetes cluster. The gateway is there already: it is neither installed nor started. For now this crate only connects to one.

- **Connecting** happens at the first call, and again by itself once lost. A gateway out of reach, one that refuses the sign-in and one older than 0.1.15 are each said in words. Signing in is with a certificate (a local gateway's way) or a token. It is spoken to over `https` only, or on this computer. A call has a minute to be answered, but for those that last (creating a sandbox may fetch its image, stopping one ends what runs there).

### Its protocol

`proto/` holds OpenShell's protocol files as released (0.1.15), and `src/protocol` the code they give for the calls made, committed: building needs neither `protoc` nor a generator. A test keeps the two together, and writes the code again for a newer release or one more call:

```sh
cargo test -p gargouille-sandbox-openshell --test protocol -- --ignored
```

## A new provider

1. A crate `gargouille-sandbox-<name>` implementing `SandboxProvider`.
2. The conformance suite in its tests, against the real thing:

   ```rust
   gargouille_sandbox::conformance!(Here);
   ```

   `Here` is a `Fixture`: how to connect to the provider again, as another run would, and a spec for a new sandbox. The suite needs `sh`, `cat` and `sleep` in it. A capability that is off is checked to be refused. What a check makes is destroyed when it ends, failed or not. Where the real thing may be missing (a server), `Fixture::lacks` says what is: the checks are skipped, each saying so. Only that is a skip: once it is there, whatever else is missing fails.
3. Only what the provider alone does is tested beside, on the suite's own sandboxes where it needs one (`conformance::run`, which destroys them).

`FakeProvider` (feature `test-support`) keeps its sandboxes in memory and runs programs written in Rust, for the tests of what uses a provider. It passes the suite too.
