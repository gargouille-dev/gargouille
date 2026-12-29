# A remote engine and sandboxed sessions: feasibility

Date: 2026-12-29. Research before any design: can the engine run as its own process, on this
machine or on a server or cluster, with the desktop app as its client, and can sessions run in
sandboxes behind a provider-neutral plugin (worktrees on the host locally; containers, microVMs,
Kubernetes or NVIDIA OpenShell on a server)? What exists, what the code allows, and the options.

## Decided after this research (2026-12-29)

- **One engine per user.** A team on a cluster runs one engine each; a hub in front can come
  later without changing the engine. Multi-tenancy is not a goal.
- **The engine creates the sandboxes** through a provider-neutral abstraction, and never knows
  how a provider works under the hood.
- **Authenticated even for one user:** paired devices, each with its own revocable token.
- **Forge tokens through the sandbox's permissions:**
  - git and the forge's API are scoped to the session's repository, and GraphQL is denied by
    default;
  - a placeholder is swapped for the real token only on allowed requests, where the provider
    can (OpenShell's credential providers);
  - otherwise the engine pushes, as today.
- **Agents in a sandbox go through an LLM provider configured in Gargouille** (ACP
  `providers/*`); a subscription's own sign-in is not offered there.

Recorded in [0009](../decisions/0009-one-engine-per-user.md) and [0010](../decisions/0010-sandbox-providers.md), planned in [#1164](https://github.com/gargouille-dev/gargouille/issues/1164). The rest of this document is the research as it was, before these choices.

Each finding says how it was checked: **code** (read in this repository), **docs** (a project's
documentation, linked), **secondary** (a vendor page or a search summary), or **inferred**.

## Summary

- **Feasible, and the code is closer to it than expected.** The engine is already UI-agnostic
  (no gpui, its own runtime), almost every call returns a one-shot `Handle<T>` (a request and
  its answer), and the app reads it through an invalidation stream (`Commit { revision,
  changes }`) followed by one `round` read: the shape of a client and server over a network,
  reconnecting by reading again (code).
- **The agent side has the seam already.** `Connection::connect(reader, writer, on_event)`
  speaks ACP over any byte stream, and Gargouille implements no ACP client file system or
  terminal: the agent does all its I/O itself, in its own folder. So a sandbox only has to hold
  **the agent process and its worktree, together**; nothing is served back from the client
  (code).
- **Two pieces of work, independent of each other:**
  1. **Engine and client apart**: a protocol, a headless `gargouille-server`, and the app
     talking to an engine that is in-process, a local daemon or a remote server.
  2. **Sandbox providers**: where a session's workspace and agent live (`host` today; Docker or
     Podman, Kubernetes with agent-sandbox, OpenShell, E2B… later), behind one trait.
  Either can come first. With the second alone, a desktop engine could already start sessions
  in a cloud sandbox. With the first alone, a server keeps worktrees on its own disk.
- **The hard parts** are not the transport. They are the places where the engine assumes the
  user's disk:
  - attachments, avatars and the images an agent shows are read from local paths;
  - git with a token (fetch, push) next to an agent that must never see it;
  - agents signing in inside a sandbox;
  - `sources.toml` and `agents.toml` written by the app, not the engine.
- **State of the art:**
  - Every product with remote agents (Zed, JetBrains, OpenHands, Claude Code on the web, Codex
    cloud, Cursor) moves *where the agent is spawned* and keeps the UI elsewhere.
  - The open, Kubernetes-native stack is **agent-sandbox** (SIG Apps, `v1beta1`) with
    **OpenShell** (CNCF) on top for policy.
  - No wire standard for sandboxes exists; every abstraction is an adapter in an SDK.

## Where the code stands

### The engine's surface (code)

- `Engine` is a concrete struct (`crates/engine/src/lib.rs:486`), held by the app as
  `Arc<Engine>` (`EngineRunner`, `crates/gargouille/src/state/engine_runner.rs:19`). No trait
  abstracts it. There are about 150 call sites in 73 files of `crates/gargouille`.
- Async calls return `Handle<T>`, a wrapper over a `oneshot::Receiver<Result<T>>`
  (`handle.rs:14`): request and response.
- Some calls are synchronous: they read configuration in memory. Examples are `reference`
  (32 call sites), `identities`, `connections() -> &[ConnectionConfig]`, `find_references`,
  `known_person`, `config_warnings`, `reaches_with_git` (`lib.rs:881-1290`). A remote client
  needs them as a **snapshot pushed to it** and kept current by `Changed::Connection` and
  `Changed::Agents`.
- Streams:

  | Stream | Type | What it carries |
  |---|---|---|
  | `changes()` | `broadcast` of `Commit` | small invalidations: entity, key, `from_seq`, a monotonic revision |
  | `agent_events()` | `broadcast` of `SessionEvent` | the heavy one: message chunks, tool calls |
  | `status()` | `watch` | the latest status |
  | `notifications()` | | |
  | `watch_details()` | RAII guard | |

- The bridge already treats a lagging receiver (`RecvError::Lagged`) as "read everything
  again" (`bridge/round.rs`, `bridge/agent_events.rs`). That is exactly a client reconnecting
  with its last revision.
- **Not transportable today:**
  - The handles and options: `EngineOptions` (trait objects, local paths), `Started` (a claim
    that deletes the session when dropped), and `Providers` (it holds a runtime handle).
  - Local paths handed to the UI: `avatars() -> HashMap<String, PathBuf>`, `ItemView.avatars`,
    `cloned`/`clone_*` returning `PathBuf`, `Workplace::{Folder, NewFolderIn, Worktree}`,
    `Attachment::File { path }` and `list_agent_sessions(folder)`.
  - Serde is missing on the error and session types. `crates/model` derives it for its store
    columns (`Item`, `ItemKey`, `Action`, review and feed types), but not for `SessionKey`,
    `Workplace`, `SessionDraft`, `Attachment`, `PromptContent`, `Transcript`, `SessionEvent`,
    `Update`, `AgentFailure`, nor for the store's `Commit`, `Change` and `Entity`. `engine::Error`
    wraps store and source errors with no serde either.
- No RPC layer, HTTP server or WebSocket crate is in the workspace. There is no headless mode
  (`main.rs`: `gargouille update` and `--login` only).

### What assumes the user's machine (code)

| Coupling | Where | Remote form needed |
|---|---|---|
| Agent process | `Connection::spawn` → `Process::spawn`: a `tokio::process::Command` with its cwd, a process group on Unix and a job object on Windows (`agent/src/connection.rs:73`, `process.rs:37`) | an `exec` in the sandbox, its stdio given to `Connection::connect` (`connection.rs:119`) |
| Program lookup | `Programs::login_shell()`, `programs.find` (`agents/mod.rs:236-277`); git through `find_program("git")` | resolved in the sandbox (its image's `PATH`) |
| Workspace | `git::prepare`: `top_level`, `fetch` with the token, `add_worktree` into `root/worktrees` (`git/mod.rs:290`); `new_folder` | created by the provider; the folder is a path *inside* the sandbox |
| Git | `Git::command` (`git/process.rs:201`) for snapshots, diffs, unsaved work, push | run where the worktree is (an exec), with tokens kept out of the agent's reach |
| Attachments | `attachments::checked`/`prompt` stat and read client paths; `look_at_file` is called by the UI; `Delivery::Link` sends a `file://` link the agent reads itself | bytes uploaded to the engine, then written into the sandbox (or embedded) |
| Images an agent shows | the UI reads `file:///` images from the session's folders (`gargouille/src/parts/images.rs`) | fetched through the engine, which reads them from the sandbox |
| Avatars | cache files, paths given to the UI | bytes or a blob URL |
| Secrets | `TokenStore` over the OS keychain (`tokens.rs:9`); the app writes some itself (`Vault`, `setup.rs:19`); `EnvValue::Keychain` resolved at spawn | a server secret store (file, Kubernetes Secret, Vault), written through the engine |
| Configuration | `sources.toml` and `agents.toml` written by the app; a change to `sources.toml` restarts the engine (`engine_runner.rs:104`); `settings.toml` feeds `GitOptions` | written through engine calls; the engine reloads them itself |
| Agent questions | `started` spawns an agent in `temp_dir()` (`agents/mod.rs:674`) | a short-lived sandbox or the server's host |

UI-only state stays with the client: `ui.toml`, `notifications.toml`, `colors.toml`, tabs and
widths (code).

## State of the art

### Sandboxes

| Provider | Isolation | Self-host | Exec and stdio streaming | Files | Snapshot, pause | Kubernetes | Licence |
|---|---|---|---|---|---|---|---|
| [OpenShell](https://docs.nvidia.com/openshell/latest/about/architecture) | Landlock and seccomp in a container, pod or microVM | yes | gRPC: exec, PTY, signals, port forwarding; SSH through the gateway | not documented | no (policy first) | yes, a driver on agent-sandbox | Apache-2.0, CNCF |
| [agent-sandbox](https://github.com/kubernetes-sigs/agent-sandbox) | `RuntimeClass` (gVisor, Kata) | yes | pod exec; SDK `commands.run` through a router | partial | `operatingMode: Suspended` (pod gone, PVCs kept) | CRDs | Apache-2.0 |
| [E2B](https://docs.e2b.dev/sandbox/persistence.md) | Firecracker | yes (`e2b-dev/infra`, needs KVM, Nomad) | yes, and PTY | yes, with watch | memory and disk pause, snapshots, fork | no | Apache-2.0 |
| [Daytona](https://daytona.io/dotfiles/updates/daytona-is-going-closed-source) | containers | old open source only | yes, sessions, PTY | yes, and git | stop, archive, fork | no | closed since June 2026 |
| [Modal](https://modal.com/docs/guide/sandbox-snapshots) | gVisor, VM | no | yes | yes | disk; memory in alpha | no | proprietary |
| [Cloudflare Sandbox](https://developers.cloudflare.com/sandbox/sdk/api/backups/) | containers on Durable Objects | no | yes | yes | folder backups to R2 | no | proprietary, open SDK |
| [Vercel Sandbox](https://vercel.com/docs/sandbox/concepts/persistent-sandboxes) | Firecracker | no | `runCommand` | yes | disk snapshot on stop | no | proprietary |
| [Fly Sprites](https://fly.io/sprites.md) | Firecracker | no | API, MCP | persistent disk | checkpoint and restore, idle sleep | no | proprietary |
| [Coder](https://coder.com/docs/ai-coder/agents/getting-started) | what its Terraform template makes | yes | SSH; AgentAPI over HTTP | over SSH | stop, start | yes (templates) | AGPL-3.0 core (not checked) |
| DevPod, devcontainers | a devcontainer on a provider | yes | SSH | SSH | per provider | a provider | MPL-2.0 (not checked) |
| [OpenHands](https://docs.openhands.dev/openhands/usage/sandboxes/overview.md) | Docker, process, remote | yes | its agent-server, HTTP and WebSocket | yes | per provider | through remote | MIT (not checked) |
| [microsandbox](https://github.com/superradcompany/microsandbox) | libkrun microVMs | yes | yes | not checked | not checked | no | Apache-2.0 |

**OpenShell, in detail (docs):**

- A gateway (the control plane: identity, sandbox state, policies, credential providers)
  talks to a supervisor beside each sandbox. They use the OpenShell Sandbox Protocol: gRPC over
  one HTTP/2 and TLS connection, carrying exec, terminals, signals and port forwarding.
- Compute drivers: Docker, Podman, Kubernetes and a microVM. Drivers written outside the
  project implement `compute_driver.proto`.
- Policies are YAML compiled to Rego:
  - the file system (Landlock) and processes (seccomp) are fixed at creation;
  - egress is denied by default, set per destination *and per program*, and changed live
    (`openshell policy set`);
  - credentials are opaque placeholders that are replaced only on their way to an allowed
    endpoint.
- SDKs exist in Rust (`openshell-sdk`), Python, TypeScript and Go.
- Its Kubernetes driver creates an agent-sandbox `Sandbox`.

**agent-sandbox, in detail (docs):**

- CRDs:
  - `Sandbox`: one pod with a stable identity, volume claim templates, `Running`/`Suspended`,
    and a shutdown time;
  - `SandboxTemplate`;
  - `SandboxClaim`: takes a sandbox from a pool or creates one, with a TTL;
  - `SandboxWarmPool`: pods started ahead of time.
- Its documented
  [Managed Agents pattern](https://agent-sandbox.sigs.k8s.io/docs/use-cases/anthropic-managed-agents/)
  is an "engine outside, executor inside" split. A dispatcher in the cluster claims a pod from a
  warm pool, binds it late to a session, applies a default-deny `NetworkPolicy`, and recommends
  gVisor.

### Isolation runtimes

- **gVisor:** a user-space kernel (`runsc`), with checkpoint and restore. Now CNCF.
- **Kata:** a VM per pod.
- **Firecracker:** a microVM. Used by E2B, Vercel and Fly.
- **microsandbox:** libkrun microVMs, on Linux KVM or macOS Hypervisor.framework.
- **Local, without a VM:** Anthropic's
  [`sandbox-runtime`](https://github.com/anthropic-experimental/sandbox-runtime) uses Seatbelt on
  macOS, bubblewrap and a network namespace on Linux, and proxies with domain allowlists. It is
  alpha on Windows.

### Remote agents in ACP clients and products

- **ACP transports.** The
  [Streamable HTTP and WebSocket RFD](https://agentclientprotocol.com/rfds/streamable-http-websocket-transport)
  is Active:
  - one `/acp` endpoint;
  - POST from the client;
  - long-lived GET streams per connection and per session;
  - `Acp-Connection-Id` and `Acp-Session-Id` headers;
  - resumption by `session/load` only, with replay left to v2.
  The v2 transports page still defines stdio alone. Goose is the reference implementation, and
  the Rust SDK 2.0 lists HTTP and WebSocket transports (secondary).
- **Zed and JetBrains** keep ACP on stdio and spawn the agent on the remote host, tunnelled
  through their own remote-development channel (docs, secondary).
- **OpenHands** is the closest prior art for a plugin interface. V0 had an abstract `Runtime`
  with Docker, local, remote, E2B, Modal, Runloop and Daytona implementations. V1 has *sandboxes*
  (`docker | process | remote`), with an agent-server inside the sandbox that the backend talks
  to over HTTP and WebSocket (docs).
- **Claude Code on the web, Codex cloud, Cursor cloud agents, Copilot coding agent:**
  - each session gets a fresh VM or container, configured from the repository (a setup script,
    `environment.json`, `copilot-setup-steps.yml`);
  - environments are cached or prebuilt;
  - egress goes through a domain allowlist (docs).
- **Container-use (Dagger):** a container and a git branch per agent, merged back through git
  (docs).
- **Cross-provider abstractions:**
  - the OpenAI Agents SDK's
    [sandbox clients](https://openai.github.io/openai-agents-python/sandbox/clients/):
    `create(manifest)`, `resume(state)`, `exec`, with Docker, E2B, Modal, Daytona, Vercel,
    Cloudflare… behind them;
  - the agent-sandbox SDKs;
  - OpenShell's `compute_driver.proto`.

  None is a wire standard (docs).

### What every sandbox API shares (inferred from the above)

1. `create(spec)`. The spec carries an image or template, resources, environment, the
   workspace source (a repository and ref, or a snapshot), an egress policy and a TTL. A warm
   pool is optional.
2. `get`, `list` by label, and a status: pending, running, suspended, stopped, failed.
3. `exec(argv, cwd, env, tty?)`. It streams stdin, stdout and stderr and gives an exit status;
   it can be signalled and resized. **This one call is enough to run an ACP agent over stdio.**
4. Files: read, write, list, stat; a tar in or out for bulk.
5. `expose(port)` or port forwarding: previews, and later an in-sandbox ACP over HTTP.
6. Stop or suspend, resume, destroy.
7. Snapshots, optionally: disk snapshots are common, memory snapshots rare.
8. An egress policy and credentials injected without handing the raw token over.
9. A description of what the provider can do, so that the engine degrades instead of failing.

## Option space

### Engine and client apart

Three ways to run it, one protocol:

```
desktop app ──(in-process: Arc<Engine>)──────────────▶ engine          today
desktop app ──(socket / named pipe, same protocol)───▶ gargouille-server on this machine
desktop app ──(WebSocket over TLS)───────────────────▶ gargouille-server on a server / cluster
```

- **The seam in the app.** Put an `EngineApi` trait (or an enum of `Local(Arc<Engine>)` and
  `Remote(Client)`) between the app and the engine, so the ~150 call sites stay as they are.
  - Every call already returns something awaitable.
  - The synchronous configuration calls read a `ClientSnapshot` kept by the client. It is
    pushed whole at connection, then on `Changed::Connection` and `Changed::Agents`.
- **The protocol: JSON-RPC 2.0 over WebSocket (inferred, preferred).**
  - It is the same framing as ACP. It follows the shape of ACP's HTTP/WebSocket RFD (an
    `initialize` with versions and capabilities, a connection id, reconnecting by reading
    again), and serde does the rest.
  - gRPC (tonic) is the alternative. It brings typed schemas and generated clients but adds
    protobuf types beside the model's, and HTTP/2 in front of every proxy.
  - HTTP with server-sent events is the simplest to proxy, but splits one session in two.
- **What goes over it:**
  - **Requests:** one method per engine call (`round`, `mark_done`, `start_with_message`…),
    each answer a `Result` with a serialisable error (a code, a message, and the engine's
    variant when the app branches on it).
  - **Pushes:** `changes` (`Commit`s, small), `status`, `notifications`, and `agent_events`
    per session subscribed to. Only the open sessions get their chunks; the rest get a
    "session changed".
  - **Reconnection:** the client gives its last revision and each open session's last
    `from_seq`. The server answers with what it can resend, or "read everything again", which
    the bridge already does on `Lagged`.
  - **Blobs:** avatars, images, an agent's `file:///` images and attachments go through
    `GET`/`PUT /blob/<id>` beside the WebSocket, not as base64 in JSON.
- **Versioning** follows the rule the repository already has for its files: a required
  version, additive changes keep it, breaking ones bump it, and unknown fields are tolerated.
  - `initialize` exchanges `protocol: { major, minor }`, the software version and capabilities.
  - The server speaks its major and the one before it. A client too new or too old is told so
    in words ("this server runs Gargouille 0.4; update it or this app"), as the configuration
    files do with "written by a newer Gargouille".
  - Client and server are released together from this workspace with one version
    (`cargo xtask set-version`). The server ships as an OCI image and a package; the desktop
    keeps its updater.
- **New crates (inferred):**

  | Crate | What it holds |
  |---|---|
  | `gargouille-protocol` | the wire types, serde, the version, no I/O |
  | `gargouille-server` | the headless binary: the engine, a listener, authentication |
  | `gargouille-client` | the remote side of `EngineApi` |

  None depends on gpui, so `check-deps` stays as it is, and the server builds for Linux with no
  GPU or desktop libraries.
- **Authentication:**
  - one user per engine at first;
  - a token (the client pairs once, the token kept in the client's keychain) or mutual TLS;
  - TLS by the server or a reverse proxy, or no public port at all behind a tailnet or SSH.
  - Several clients at once (two laptops) cost little: the engine already broadcasts to every
    listener.
- **What has to move into the engine:**
  - writing `sources.toml` and `agents.toml` (they become calls), and reloading sources without
    a restart;
  - the secrets the app writes itself (the `Vault`);
  - `settings.toml`'s `clone_roots` and session-folder root, which are server-side.

  `ui.toml` stays with the client.
- **A local daemon has its own value**, even with no server: the engine and its sessions
  survive the window closing or the app updating, and a second client (a CLI) can attach.

### Sandbox providers

Two traits, with `host` (today's behaviour) as the first implementation:

```rust
/// Where sessions' workspaces and agents live: the host, Docker, Kubernetes, OpenShell…
trait SandboxProvider: Send + Sync {
    fn capabilities(&self) -> Capabilities;          // suspend, snapshot, files, expose, pool…
    async fn create(&self, spec: SandboxSpec) -> Result<Box<dyn Sandbox>>;
    async fn attach(&self, id: &SandboxId) -> Result<Box<dyn Sandbox>>; // after a restart
    async fn list(&self, labels: &Labels) -> Result<Vec<SandboxInfo>>;
}

/// One session's place: its worktree and its agent, together.
trait Sandbox: Send + Sync {
    fn id(&self) -> &SandboxId;
    fn workdir(&self) -> &str;                       // a path inside the sandbox
    async fn exec(&self, cmd: ExecSpec) -> Result<Exec>; // stdin, stdout, stderr, wait, kill
    async fn read(&self, path: &str, limit: u64) -> Result<Bytes>;
    async fn write(&self, path: &str, bytes: Bytes) -> Result<()>;
    async fn suspend(&self) -> Result<()>;           // when capable
    async fn resume(&self) -> Result<()>;
    async fn destroy(&self) -> Result<()>;
}
```

How the engine's paths map onto it (code, inferred):

- **The agent.**
  - Today: `command()` → `Connection::spawn(command, folder)`.
  - Then: `sandbox.exec(ExecSpec { argv, env, cwd: workdir })`, whose stdio goes to
    `Connection::connect`, and stopping is `kill`.
  - `Process`'s process group and job object stay the `host` implementation's business.
- **Program lookup.** The `host` provider keeps `Programs`. In a container, the image's `PATH`
  answers, and "installed" is asked with `command -v` in the sandbox or declared by the
  template.
- **The workspace.** `git::prepare`, `new_folder` and their removal become the provider's
  `create` and `destroy`. Locally, `host` keeps worktrees of the user's clones. On a server,
  each session gets a fresh clone or a volume seeded from a snapshot.
- **Git without giving the agent a token.** Today's rule is "the agent gets no token". It holds
  if the engine keeps bare mirrors and **moves commits over exec, never credentials**:
  - **Seeding:** the engine fetches with its token into its mirror, then sends the commits into
    the sandbox (`git push` through a transport that runs `git receive-pack` over `exec`, or a
    `git bundle` written with `write`).
  - **Snapshots and diffs:** `git` run in the sandbox. They need no token.
  - **Push:** the engine fetches the session's `HEAD` from the sandbox (`git upload-pack` over
    `exec`) into its mirror, then pushes from there with its token, as today.

  The alternative on Kubernetes is a git sidecar container that holds the token and shares the
  workspace volume with the agent's container. It is simpler for git, but the token is in the
  pod. OpenShell's credential placeholders are a third way.
- **Attachments and images.**
  - An attachment is uploaded to the engine as bytes. It is embedded when the agent takes
    embedded context, else written into the sandbox (`write`) and linked by its in-sandbox path.
  - The images an agent shows (`file:///` in its sandbox) are read through `sandbox.read` and
    served to the client as blobs.
- **Detached and resumed.** A detached session's sandbox is suspended where the provider can
  (agent-sandbox `Suspended`, E2B pause, Fly sleep). Resuming it starts the agent again and
  sends `session/resume`, as today. A provider that cannot suspend keeps the sandbox running or
  destroys it after the session's last snapshot, which the engine has pulled into its mirror.
- **Agent sign-in in a sandbox.** This is the least settled part.
  - Interactive OAuth (subscriptions) needs a browser on the client's side. It can be forwarded
    with ACP `auth/login`, which may wait while the user follows a URL, and with `auth.terminal`,
    which Gargouille does not advertise.
  - API keys go in through ACP `providers/set`, which Gargouille already applies
    (`agents/route.rs`), or through the environment from the server's secret store. Both leave
    the key in the agent's memory, unless OpenShell replaces placeholders on the way out.
- **Policy.** `SandboxSpec` carries an egress allowlist (the forge, the model provider, package
  registries). Providers that enforce it (OpenShell, `NetworkPolicy`, srt locally) say so in
  their capabilities, and the UI shows when a session runs without one.
- **Plugins.** Start with providers compiled in, behind the trait, each behind a cargo feature:
  - `host`;
  - `docker`/`podman`, which proves exec, ACP and git over exec on one machine;
  - `kubernetes`, agent-sandbox through `kube-rs`, exec through the pod `exec` subresource, so
    no daemon in the sandbox;
  - `openshell`, through its Rust SDK.

  Providers outside the binary come later, through a small process protocol: a plugin is a
  program speaking JSON-RPC on stdio, the way ACP agents, Terraform providers and OpenShell's
  out-of-tree compute drivers work. That avoids committing to WASM or dynamic libraries, which
  `unsafe_code = "forbid"` rules out anyway.

### On Kubernetes (inferred, from the docs above)

- **The engine** is a `StatefulSet` with one replica and a PVC: SQLite in WAL mode has one
  writer, and an engine serves one user. It is exposed through an Ingress (TLS, WebSocket) or
  only on a tailnet. Configuration comes from a `ConfigMap` mounted as `sources.toml` and
  `agents.toml`; secrets from a `Secret` or Vault behind `TokenStore`. That is consistent with
  the rule against configuration from environment variables.
- **Sessions:**
  - a `SandboxClaim` per session, from a `SandboxTemplate` (the image with the agents and git,
    a `RuntimeClass` of gVisor or Kata, a workspace PVC), and optionally a `SandboxWarmPool`;
  - a default-deny `NetworkPolicy` with the allowlist;
  - the engine's ServiceAccount allowed to manage sandboxes and `pods/exec` in one namespace;
  - suspension is `operatingMode: Suspended`, and the worktree stays on its PVC.
- **With OpenShell**, the engine talks to OpenShell's gateway instead, and OpenShell drives
  agent-sandbox. That adds per-program egress rules, Landlock and credential placeholders, at
  the cost of one more control plane.
- **A Helm chart** installs the engine, its PVC, the RBAC and the templates. agent-sandbox (or
  OpenShell) is a prerequisite installed separately.

## Phases (a possible order, not decided)

1. **Seams with no change in behaviour:**
   - `SandboxProvider` and `Sandbox` with the `host` implementation;
   - git through a runner (a local process or an exec);
   - attachments as bytes and the UI's `look_at_file` through the engine;
   - avatars and an agent's images as bytes;
   - serde on the session types and a serialisable error.
2. **`EngineApi` in the app** with the in-process implementation, and the client snapshot for
   the synchronous configuration calls.
3. **`gargouille-protocol` and `gargouille-server`**, the app connecting to a local daemon,
   then to a remote one:
   - versions negotiated at `initialize`;
   - blobs over HTTP;
   - reconnection by revision;
   - writing configuration and secrets through the engine.
4. **A `docker` or `podman` provider:** exec-based ACP, git over exec and suspension proved on
   one machine.
5. **A `kubernetes` provider** on agent-sandbox, and a Helm chart for the engine.
6. **An `openshell` provider**, and the protocol for providers outside the binary.

## Open questions

- **Round cost over a network.** A round reads whole lists (the inbox with done items). Over a
  network it may need pages or diffs against the client's revision. Nobody has measured it yet.
- **Agent sign-in in sandboxes.** Subscriptions or API keys only? Forwarding `auth/login` URLs
  to the client?
- **Opening a session's folder.** Editors, terminals and "show in folder" have nothing local to
  open. They need SSH, `openshell sandbox connect`, or an editor's remote tunnel.
- **Notifications with no client connected.** Web push, the forge, nothing?
- **Offline.** A desktop with a remote engine and no network shows nothing. Should it keep a
  read-only cache?
- **Which first target:** a local daemon, a single server with Docker, or Kubernetes?
- ~~One engine per user, or several users per engine.~~ One per user (decided above).
- **OpenShell, checked in its docs (v0.1.14):**
  - credentials are `openshell:resolve:env:KEY` placeholders, swapped only for an allowed
    program, host and path, otherwise refused with a 403 `credential_endpoint_mismatch`;
  - `protocol: rest` rules on method and path apply after TLS termination by a per-sandbox CA;
  - GraphQL is seen as `POST /graphql` unless it has its own endpoint;
  - the Rust SDK's `exec` buffers its output, so streaming needs the raw
    `ExecSandboxInteractive` gRPC call;
  - there is no built-in GitHub profile;
  - file upload exists in the CLI; download was not found.
  ([providers](https://docs.nvidia.com/openshell/latest/how-it-works/providers/overview.md),
  [network rules](https://docs.nvidia.com/openshell/latest/how-it-works/policies/network-rules.md),
  [GitHub push tutorial](https://docs.nvidia.com/openshell/latest/tutorials/github-push-access.md),
  [Rust SDK](https://docs.nvidia.com/openshell/latest/sdk/rust.md))
