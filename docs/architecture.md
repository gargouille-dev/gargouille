# Architecture

## Crates

Dependencies point down: no crate depends on the one that uses it, or on a sibling's private
modules.

**The backend never depends on gpui.** The backend crates (`gargouille-model`, `-source`, the source kinds (`-github`, `-gitlab`, `-jira`),
`-store`, `-agent`, `-sandbox`, `-sandbox-host`, `-sandbox-openshell`, `-llm`, `-engine`, `-platform`) are used by the desktop app and stay testable without a GPU;
`cargo xtask check-deps` fails if one of them reaches a gpui crate, even indirectly. Only the
desktop crates (`gargouille`, `gargouille-ui`, `gargouille-update`) may.

Read this index, then only the topic file your task touches (each is a few KB).

<!-- crates:start -->
| Crate | Role |
|---|---|
| `gargouille` | The app: setup, commands and key bindings, the main window, `gargouille update`; strings in `locales/ui.yml` ([decision](decisions/0003-i18n.md)). Modules and what each does: [app crate](architecture/app-crate.md). Its bridge to the engine: [bridge](architecture/bridge.md). |
| `gargouille-ui` | Components on top of gpui-kit ([design](design.md)); feature `stories` and the `gallery` binary to review them; feature `test-support` renders stories offscreen for the [visual tests](testing.md); each component's behaviour has its window tests in `crates/ui/tests` ([kit window tests](testing.md#kit-window-tests)) |
| `gargouille-update` | The app updating itself: `UpdateState` (what the UI shows), the `Updater` trait and cargo-packager's implementation, the update channels and keys ([updates](updates.md)) |
| `gargouille-engine` | The backend facade: owns a tokio runtime, the store and a connector per connection (`sources.toml`); syncs feeds, reads items, decides what needs the user, runs briefs and agent sessions, publishes changes. [Feeds and details](architecture/engine-sync.md), [briefs and model calls](architecture/engine-briefs.md), [agent sessions](architecture/engine-agents.md), [git](architecture/engine-git.md), [palette search](architecture/palette.md). |
| `gargouille-model` | Plain types: item keys (`github:github.com/acme/widget!12`), items, details, actions, feed entries, review, agent session and prompt types. [Details](architecture/model-and-source.md). |
| `gargouille-source` | The traits a source kind implements (`SourceKind`, `Connector`) and their types, and the shared HTTP client (`http`). [Details](architecture/model-and-source.md). |
| `gargouille-github` | GitHub and GitHub Enterprise. [Details](architecture/connectors.md). |
| `gargouille-gitlab` | GitLab, gitlab.com or self-hosted. [Details](architecture/connectors.md). |
| `gargouille-jira` | Jira, Cloud or Server and Data Center. [Details](architecture/connectors.md). |
| `gargouille-agent` | Coding agents over the [Agent Client Protocol](https://agentclientprotocol.com), the only crate that depends on its SDK. [Details](architecture/acp.md). |
| `gargouille-sandbox` | What the engine asks of any place a session runs: the traits `SandboxProvider` and `Sandbox`, a process and its streams, what a provider can do; no provider. Feature `test-support`: the conformance suite every provider passes, and a fake provider that passes it. [Details](architecture/sandbox.md). |
| `gargouille-sandbox-host` | Sessions on this machine: a sandbox is a folder of the user's or the engine's, its programs are processes of this machine, found on the login shell's `PATH`. [Details](architecture/sandbox.md). |
| `gargouille-sandbox-openshell` | Sessions in sandboxes of an OpenShell gateway, on a computer or in a cluster: a client of its gRPC protocol, and the provider. Not used by the app yet. [Details](architecture/sandbox.md#openshell-gargouille-sandbox-openshell). |
| `gargouille-llm` | LLM providers: [`providers.toml`](configuration.md#providerstoml), provider tests and Gargouille's own model calls. [Details](architecture/llm-and-brief.md). |
| `gargouille-brief` | Briefs, without I/O: rules, prompt, schema, guard, fingerprint. [Details](architecture/llm-and-brief.md). |
| `gargouille-store` | The local database (SQLite, WAL): a rebuildable cache and authoritative user data. [Details](architecture/store.md). |
| `gargouille-platform` | The app's identity, where its files go, how it was installed, secrets in the system store, where a program is (`find_program`: `PATH`, `PATHEXT` on Windows), one Gargouille at a time (`instance`: a file lock in the state directory, and a request file another one started writes), the desktop (`desktop`, `tray`: the tray icon and its native menu, whether the desktop shows one; `login`: running with no window and starting at login, through the Background portal on Linux, an XDG autostart entry on Linux, a launch agent on macOS, the `Run` key on Windows); the only crate that reads the environment |
| `xtask` | Repository tasks: `check-docs`, `check-deps`, `check-ui`, `check-layers`, `visual`, `bless`, `package`, `smoke`, `update-e2e`, `set-version`, `record-agent` |
<!-- crates:end -->

`cargo xtask check-docs` fails when this table and the workspace disagree.

## Topics

- [The reactive bridge](architecture/bridge.md): before any app screen: threads, rounds, lists, open items, notifications, the window, the status bar
- [Items, images and people in text](architecture/live-text.md): live item chips and references, Markdown images, `@` mentions
- [Command palette](architecture/palette.md): the store's full-text search, link pasting, a search at a source
- [Agent sessions in the app](architecture/session-views.md): the Agents place, a session's tab, composer attachments, session git views, reviews
- [App crate modules](architecture/app-crate.md): where something lives in `gargouille`
- [Engine: feeds and details](architecture/engine-sync.md): sync, background and live details, attention, fetching items
- [Engine: briefs and model calls](architecture/engine-briefs.md): providers, `complete`, briefs and their outcomes
- [Engine: agent sessions](architecture/engine-agents.md): agent config, sessions, prompts, attachments, sub-agents, the transcript writer
- [Engine: workspaces and git](architecture/engine-git.md): where a session works, worktrees, clones, snapshots, links, push
- [Sandboxes](architecture/sandbox.md): where a session runs, what a provider answers for, the conformance suite
- [Store](architecture/store.md): tables, migrations, transcripts, the full-text index
- [Model and source traits](architecture/model-and-source.md): plain types, `SourceKind`, `Connector`, the HTTP client
- [GitHub, GitLab, Jira](architecture/connectors.md): what each source kind reads and writes
- [Agent crate (ACP)](architecture/acp.md): connections, requests, the v1 and v2 adapters, the fake agent
- [LLM and brief crates](architecture/llm-and-brief.md): provider tests, model calls, rules, prompt, guard

## Where to start for a task

- A new source kind: [model and source](architecture/model-and-source.md), then a kind in [connectors](architecture/connectors.md).
- An app screen: [the bridge](architecture/bridge.md), the [app crate](architecture/app-crate.md), then [design.md](design.md).
- A change to what needs the user, a feed or background reads: [engine feeds](architecture/engine-sync.md).
- Briefs or a model call: [engine briefs](architecture/engine-briefs.md), then [LLM and brief](architecture/llm-and-brief.md).
- Agent sessions: [engine agents](architecture/engine-agents.md), [acp](architecture/acp.md), then [session views](architecture/session-views.md).
- A new kind of place for sessions to run: [sandboxes](architecture/sandbox.md).
- A session working in git: [engine git](architecture/engine-git.md).
- A new table or migration: [store](architecture/store.md).
- Search: [palette](architecture/palette.md).
- Mentions, chips or images in text: [live text](architecture/live-text.md).
