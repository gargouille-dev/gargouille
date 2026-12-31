# Sandboxes (`gargouille-sandbox`)

Read this to work on where a session runs, or to write a provider. The engine's side is [workspaces and git](engine-git.md) and [agent sessions](engine-agents.md); why it is so: [decision 0010](../decisions/0010-sandbox-providers.md).

`gargouille-sandbox` holds the abstraction alone. The engine depends on it and never on a provider; each provider is a crate of its own (`gargouille-sandbox-<name>`) that never depends on the engine; the binary chooses them (`cargo xtask check-deps`).

## What a provider answers for

| | What it is |
|---|---|
| `SandboxProvider` | A sandbox's life: `create`, `attach` (again, by its id), `list` (by its labels), `stop` and `start`, `destroy`; and `renew`, for a token that changed |
| `Sandbox` | What is done inside one: `exec`, `read`, `write`, and where its workspace is (`workdir`) |
| `Process` | A command running there: its three streams, and its end (`Running`). An agent speaking ACP needs nothing more |
| `Forge` | Repositories of one forge a sandbox may use, each to read or to write, and the token for them ([below](#the-repositories-it-may-use)) |
| `Capabilities` | What it can do, whether it limits what a sandbox reaches (`egress_enforced`), and whether it keeps tokens from what runs there (`keeps_secrets`) |

- **Life and inside are apart.** A sandbox left by another run is destroyed by its id, without starting it to get at it.
- **What it can't do is said, never pretended**: `Error::Unsupported`, and the capability is off. The engine reads capabilities, never a provider's name.
- **Stopped is not gone.** A stopped sandbox is found again (`attach`), and answers `Error::Stopped` until it is started; a destroyed one, `Error::Gone`.
- **A relative path is the workspace's**, a file's as a command's `dir`; a relative program is from that `dir`.
- **Labels** keep to what every provider takes: 63 ASCII letters, digits, `-`, `_` and `.` at most.
- **An id is the provider's**: the engine keeps it and never reads it.
- **A process stopped or dropped ends**: stopped, it has two seconds to end by itself once its input is closed, then is killed; dropped, it is killed at once.
- **Nothing outlives its sandbox**, whatever the provider. Stopping a sandbox ends all that runs there. Until then, what a process left running may stay: a provider may end it earlier, but none has to, so who wants a clean start stops the sandbox. Where sandboxes can't be stopped (`Capabilities::stops` is off: this machine), only the process can keep the promise: all it started ends with it.
- **A `Command` is no shell's**: arguments go as they are. Its variables may be secrets: `Debug` never prints their values.
- Errors say what failed in no provider's terms (`NoProgram`, `Gone`, `TooLarge`…); `Failed` is what the provider said, for the user.

## The repositories it may use

An agent in a sandbox clones, pushes, opens pull or merge requests and reviews them by itself, with `git`, `gh` and `glab`. `SandboxSpec::forges` says where it may:

| | Allowed |
|---|---|
| `Access::Read` | Clone and fetch; read the repository's part of the REST API, but for its secrets |
| `Access::Write` | Also push; open, review, comment on and merge its pull or merge requests; create, edit, label and close its issues; run its checks again or cancel them. Not its settings, hooks, keys, members, releases, nor deleting it |
| `Forge::graphql` | Off unless asked. No provider can tell which repository a query is about: allowed, it reaches every one the token does |

- **The token never enters the sandbox.** The tools find a placeholder where they look for a token, and the provider puts the token in its place on the way, for the requests above only.
- **A provider that can't do so gets no token**: `Capabilities::keeps_secrets` is off, and it refuses a sandbox with a `Forge`. This machine is one: there, an agent uses what the user is signed in with.
- **A `Secret` has a name**, its account in the keychain. When a connection's token changes or is removed (`Engine::token_changed`), `renew` tells every sandbox that has it, and what runs there goes on.
- **It is about repositories, not branches**: who may push to one may push to its default branch, forced too. Only the forge's own protection of branches prevents it.

The engine gives no sandbox a `Forge` yet (#1171).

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

### Its forges

For each `Forge` of a sandbox, two things of its own at the gateway, named after it (`garg-…-github`) and removed with it, the token first: a **profile**, its rules, and a **provider**, its token. Making them needs the `Admin` role in the gateway's workspace.

- **What no rule names is refused** (403), other repositories and the forge's web pages included. A rule is a method and a path, on requests OpenShell reads whole (`protocol: rest`, `enforcement: enforce`: by default it only logs).
  - git: `info/refs`, `git-upload-pack`, and `git-receive-pack` to write, with `.git` at the end of the repository's address or without. Not Git LFS (#1219).
  - GitHub: `/repos/<path>` and `/repositories/<number>`, which `gh api --paginate` is sent to.
  - GitLab: `/projects/<path, its / as %2F>` and `/projects/<number>`.
  - Whose token it is: `GET /user`, which agents ask first, and `GET /`, the API's list of its addresses.
- **What shows secrets is denied**, to read as to write, whatever the token may: the secrets and variables of CI, on GitHub its secret scanning, on GitLab its trigger, deploy and access tokens, its schedules (they hold variables), secure files and Terraform's states; webhooks and integrations on both. The list is in `forge.rs`.
- **An address is matched as it is sent on**: `..`, `//`, `;` and needless encodings are resolved first or refused. Capitals count: a path is written as the forge writes it.
- **The placeholder** is in `GH_TOKEN` (`GH_ENTERPRISE_TOKEN` on a server of one's own) or `GITLAB_TOKEN`, and git reads it from there through a credential helper, set by variables (`GIT_CONFIG_*`). It stays the same when the token changes. Two forges whose tools share a variable can't be in one sandbox.
- **It is sent as `Authorization`**, the only header it is swapped in: `glab` is told so (`GLAB_IS_OAUTH2`), and `curl` is not to use `PRIVATE-TOKEN`.

**What it can't hold**, as OpenShell reads neither a request's body, nor an answer, nor what is pushed:

- On GitLab, a merge request opened from an allowed project may name another as its target (`target_project_id`, or a push option), and is then opened there, if the token may. Only a token limited to its projects prevents it.
- On GitLab, reading a project gives its `runners_token` to a maintainer's token, where runners still register with one.

**`gh auth status` says the token is invalid** while GraphQL is denied: it asks who the user is with it. `gh api user` works. `glab auth status` knows only the hosts of its configuration: on a GitLab of one's own, `glab api user` works.

### Its network is open

`Capabilities::egress_enforced` is off. OpenShell refuses all that no rule allows, and has no rule for "everything"; the widest one it takes leaves closed:

| Closed | Why |
|---|---|
| Names of one or two labels (`pypi.org`, `github.com`), unless in `OpenShellOptions::names` | It resolves only the names its rules hold, and refuses `*.org` |
| Ports but 22, 80, 443, 3000, 4000, 5000, 8000, 8080, 8443, 9000, 9418 and 11434 | A rule lists its ports, and each connection takes about 8 ms more for a thousand |
| A forge the sandbox uses, but for what its rules allow | Its host is left to them, its port alone |
| UDP | It carries TCP only |
| The gateway's loopback, link-local addresses, ports 2379, 2380, 6443, 10250 and 10255 | No rule can open them |

Private addresses are open, by number or by name.

TLS is not read on the way, with one exception: OpenShell refuses two rules for the same host and port that differ on it, so in a sandbox with a forge, names of three labels or more have theirs read on that forge's port (443, most often). Programs there see OpenShell's own authority, which the usual variables point them to, and HTTP/1.1. The placeholder is refused there (403), never swapped.

A server whose certificate comes from a private authority needs it in the gateway's `additional_ca_bundle`, which sandboxes then trust.

### Its tests

The conformance suite needs a real gateway, and says so where there is none, as in CI. With `openshelld` running on this computer, signed in to as OpenShell's own command line is:

```sh
export GARGOUILLE_OPENSHELL_GATEWAY=https://127.0.0.1:17670
export GARGOUILLE_OPENSHELL_CERTIFICATES=~/.config/openshell/gateways/openshell/mtls
export GARGOUILLE_OPENSHELL_IMAGE=an/image:1
cargo test -p gargouille-sandbox-openshell --test gateway -- --test-threads 2
```

What a sandbox may do at a forge is tested against that gateway and a forge of the test's own (`tests/forge.rs`), on this computer. The image then also needs `git`, `curl`, `gh` and `glab`, and the gateway, in its `additional_ca_bundle`, the authority of the forge's certificate (`tls.crt`, `tls.key`), made for this address:

```sh
export GARGOUILLE_OPENSHELL_FORGE=192.168.1.2:8443
export GARGOUILLE_OPENSHELL_FORGE_CERTIFICATES=a/folder
cargo test -p gargouille-sandbox-openshell --test forge -- --test-threads 1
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
