# 0010. Sessions run behind a sandbox provider abstraction

Date: 2026-12-29. Status: accepted.

## Context

A session's agent and its workspace run today on the engine's machine, in a worktree or a
folder. With the engine on a server
([#1164](https://github.com/gargouille-dev/gargouille/issues/1164),
[research](../research/2026-12-29-remote-engine-and-sandboxes.md)), sessions should run in
sandboxes: containers, microVMs, Kubernetes pods (agent-sandbox), NVIDIA OpenShell, or
providers we don't know yet. There is no common wire protocol for sandboxes: every
cross-provider tool is an adapter in an SDK.

Two facts make this possible:
- Gargouille implements no ACP client file system or terminal. The agent does all its I/O
  itself, so only the agent and its workspace need to be together.
- `gargouille-agent` already speaks ACP over any byte stream (`Connection::connect`).

## Decision

- **An abstraction of our own.** `gargouille-sandbox` holds only the traits
  (`SandboxProvider`, `Sandbox`), the spec, the policy, the capabilities, the errors and a
  conformance suite. It depends on `gargouille-model` at most.
- **Each provider is its own crate**, depending on `gargouille-sandbox` and never on the engine:
  - `sandbox-host`, today's worktrees and processes;
  - `sandbox-docker`;
  - `sandbox-kubernetes`;
  - `sandbox-openshell`.
  The binary chooses which ones it builds in.
- **The engine states intent and reads capabilities.** It never knows a provider's name or types:
  - It says what a session may reach: its repositories, read or read and push; the forge's API
    for them; no GraphQL; the model provider's endpoint.
  - Each provider translates that into its own terms, or says through its capabilities that it
    can't, and the engine degrades or refuses with a reason.
- **The agent uses git and the forge itself, within a policy** (changed on 2026-12-31).
  - It clones, pushes, opens pull or merge requests and reviews them. The user chooses the
    repositories, each to read or to write, and the provider holds the agent to them.
  - Forge tokens never reach it: the sandbox has a placeholder, which the provider swaps for the
    token only on allowed requests. A provider that can't do that is given no token.
  - GraphQL is denied unless allowed, as a policy can't tell which repository a query is about.
  - The first design had the engine keep a copy of each repository and move commits in and out of
    the sandbox. It did by hand what git does, kept the agent from the forge's own tools, and
    failed on a large repository
    ([#1171](https://github.com/gargouille-dev/gargouille/issues/1171)).
- **Agents in a sandbox reach their model through an LLM provider configured in Gargouille**
  (ACP `providers/*`). A subscription's own sign-in is not offered there.
- **Providers outside the binary come later, if wanted**, as programs speaking a small JSON-RPC
  protocol on stdio, as ACP agents do. WASM and dynamic libraries are out: they would need
  `unsafe` ([0001](0001-no-unsafe.md)).

## Consequences

- One conformance suite runs against every provider and a fake one: create, exec with streams,
  files, policy, suspend, destroy, and attaching after a restart.
- A provider can be added, or dropped (Daytona went closed source in 2026), without touching the
  engine.
- `cargo xtask check-deps` gains the rule that provider crates don't depend on the engine.
- Sandbox images are published from
  `gargouille-dev/sandbox-images` (to be created, #1181).
