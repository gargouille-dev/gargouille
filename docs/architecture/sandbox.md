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

Sandboxes of an [OpenShell](https://github.com/ai-openshell/openshell) gateway, which runs them with Podman on a computer or in a Kubernetes cluster. The gateway is there already: it is neither installed nor started. The app does not use this crate yet.

- **Connecting** happens at the first call, and again by itself once lost. A gateway out of reach, one that refuses the sign-in and one older than 0.1.15 are each said in words. Signing in is with a certificate (a local gateway's way) or a token. It is spoken to over `https` only, or on this computer. A call has a minute to be answered, but for those that last (creating a sandbox may fetch its image, stopping one ends what runs there).
- **One provider is one gateway**, with its templates by name: an image, CPUs and memory (4 and 8 GiB unless said). `SandboxSpec::template` chooses one.
- **A sandbox is asked for whole**, its policy too: without one, the gateway would take the image's own. It carries the label `made-by=gargouille`, so that the user's other sandboxes at the same gateway are never listed.
- **An image** needs `/bin/sh`, `cat`, `mkdir`, `sleep`, `wc`, and the folder `/sandbox`, of a user that is not root. One that declares a volume (`VOLUME`) is refused, unless it is `/sandbox` itself (0.1.15-pre.5, Podman). `bash` is not needed.
- **`HOME` is `/sandbox`** for every program, whatever the image says, unless the command says otherwise: only `/sandbox`, `/tmp` and `/dev/shm` can be written to, and only `/sandbox` is kept when the sandbox is stopped, so an agent finds its sessions again.
- **Everything inside is a command**, over one call each (`ExecSandboxInteractive`), files too. A small script says that the program is there before it becomes the program, so that one that is not is told apart from one that ends with 127.
- **A program is ended by cutting its call**: the gateway kills it, with the processes of its group, even one that ignores `SIGTERM`. A process it put in a group of its own, or left behind when it ended, stays until the sandbox is stopped, which ends everything.
- **Its limits**: a variable's value holds no line break and 32 KiB at most. A command's end is known once its outputs are closed: what it left running with them holds its end back. A file written is not replaced at once: given up midway, it may hold a part, as on this machine.
- **It holds nobody back**: a program that leaves some 4 MiB of its input unread is ended, with 74 and no word (0.1.15). So a file is written by parts, each once the one before is there. What is large goes as a file, never to a program that may read it slowly.
- **Starting and stopping** work from whatever state a sandbox is in: one that is on its way is waited for first. A gateway that restarts ends what runs and may leave its sandboxes failed; `start` brings them back, their files kept. Nothing here suspends a sandbox. One suspended by someone else is started afresh: its files are kept, what it held in memory is not.

### Its network is open

`Capabilities::egress_enforced` is off. OpenShell refuses all that no rule allows, and has no rule for "everything"; the widest one it takes leaves closed:

| Closed | Why |
|---|---|
| Names of one or two labels (`pypi.org`, `github.com`), unless in `OpenShellOptions::names` | It resolves only the names its rules hold, and refuses `*.org` |
| Ports but 22, 80, 443, 3000, 4000, 5000, 8000, 8080, 8443, 9000, 9418 and 11434 | A rule lists its ports, and each connection takes about 8 ms more for a thousand |
| UDP | It carries TCP only |
| The gateway's loopback, link-local addresses, ports 2379, 2380, 6443, 10250 and 10255 | No rule can open them |

Private addresses are open, by number or by name. TLS is not read on the way: a server whose certificate comes from a private authority needs it in the gateway's `additional_ca_bundle`, which sandboxes then trust.

### Its tests

The conformance suite needs a real gateway, and says so where there is none, as in CI. With `openshelld` running on this computer, signed in to as OpenShell's own command line is:

```sh
export GARGOUILLE_OPENSHELL_GATEWAY=https://127.0.0.1:17670
export GARGOUILLE_OPENSHELL_CERTIFICATES=~/.config/openshell/gateways/openshell/mtls
export GARGOUILLE_OPENSHELL_IMAGE=an/image:1
cargo test -p gargouille-sandbox-openshell --test gateway -- --test-threads 2
```

What needs no gateway (what is asked of it, its refusals, the streams) is tested against a fake one, in the tests' own process.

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
