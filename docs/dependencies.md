# Dependencies

A maintained crate beats our own code. Before adding one, check:

- its last release (within a year) and that more than one person can publish it, or that a known
  organisation maintains it;
- its licence (permissive, see `deny.toml`, so that Gargouille's own GPL-3.0-or-later can change
  again) and `cargo deny check`;
- that it does not duplicate one already in the graph.

Then add a row here, in the same pull request.

Renovate keeps them current: it updates `Cargo.lock` (the exact versions we build with) when a
newer version fits the requirement in `Cargo.toml`, and changes `Cargo.toml` only for a version
outside it, such as a new major version or a new gpui-kit.

| Crate | For | Why this one |
|---|---|---|
| `agent-client-protocol` (no features) | `gargouille-agent` only, in its `v1` adapter: talking to coding agents (ACP v1); its recorder (the requests Gargouille sends) and the fake agent of the tests | The protocol's own Rust SDK, maintained by its organisation (agentclientprotocol; authored by Zed). Without `process`: agents are spawned with tokio, so no async-io or async-process |
| `ashpd` (0.14, `async-io`, `background`), Linux only | `gargouille-platform`: the session bus, to know whether the desktop shows a tray (a `StatusNotifierWatcher`); the Background portal, to run with no window ([#101](https://github.com/gargouille-dev/gargouille/issues/101), [#102](https://github.com/gargouille-dev/gargouille/issues/102)), and registering the host app with the portals | Already in the graph through oo7 and gpui-kit, same version and runtime: no new crate (gpui's Linux platform still uses 0.13, so both versions are in the graph). One publisher (bilelmoussaoui, a GNOME and Flathub maintainer, who also maintains oo7); the Rust client of the XDG desktop portals |
| `anyhow` | Errors in the app, `xtask` and test support | The standard for application errors |
| `getrandom` (0.4) | `gargouille-engine`: the system's random bytes, for the PKCE verifier and the `state` of a sign-in to a provider | rust-random organisation; already in the graph (through `rand`, `uuid` and others), and nothing more than the system call |
| `clap` | `gargouille`: the command line (`gargouille update`) | The standard; derive API |
| `base64` | `gargouille-update`: reading the minisign key id; `gargouille-agent`: images, audio and binary resources in prompts, as ACP sends them; `gargouille-engine`: git's `Authorization: Basic` header, and the PKCE verifier and challenge of a sign-in to a provider | The standard; the version the updater and reqwest already use |
| `cargo-packager-updater` (git revision) | `gargouille-update`: checking, verifying and installing updates | Signed packages and signed versions ([decision](decisions/0004-updater.md)); pinned to a revision of its main branch for the version check |
| `cargo_metadata` | `xtask`: the workspace's packages | Typed `cargo metadata`, maintained by the Rust tooling community |
| `futures` | `gargouille-source`: boxed futures in the source traits; `gargouille-github`: concurrent reads; `gargouille-llm`: a provider's two API forms tested at once, a model's answer raced with its timeout | rust-lang organisation |
| `jiff` (`std` only) | `gargouille-model`: the forges' RFC 3339 times | Already in the graph through gpui-component, same version. One publisher (BurntSushi, who also maintains `regex`) |
| `keyring` | `gargouille-platform` on macOS and Windows: the Keychain and the Credential Manager | Two publishers; the standard cross-platform keyring |
| `gpui-kit` (`=1.1.0`) | `gargouille-ui`: GPUI, its components, icons | The kit the app is built on, on official GPUI (`gpui` 0.3; GPUI Fast is an option we don't turn on). Pinned exactly: it pins every gpui crate, and a bump is reviewed by hand |
| `icu_normalizer` (`compiled_data` only) | `gargouille`: letters without their accents, for the settings' search | The Unicode consortium's (ICU4X); already in the graph, same version (through `url`) |
| `image` (PNG only) | `gargouille-ui` feature `test-support`: reading and writing golden images | Already in the graph through gpui, same version |
| `etcetera` | `gargouille-platform`: the platform's data, config, state and cache directories | Follows XDG, Apple and Windows conventions; two publishers, released within the year. `directories` and `dirs` have one publisher, and `directories` no release since January 2025 |
| `markdown` | `gargouille-ui`: finding the plain text of Markdown, where references to items are looked for | Already in the graph through gpui-kit, same version: the parser gpui-kit draws Markdown with, so both read a text alike. Maintained by wooorm (micromark, remark) |
| `oo7` (0.7, `async-std`, `native_crypto`) | `gargouille-platform` on Linux: the Secret Service | Two publishers (linux-credentials). The version and features gpui already uses, so there is one copy and no tokio runtime is needed |
| `png` (0.18) | `gargouille-platform`: decoding the tray icon | Already in the graph through gpui and tray-icon, same version. image-rs organisation |
| `regex` | `gargouille-model`: fencing untrusted text; `gargouille-agent` feature `recorder`: token formats and names scrubbed from recordings | rust-lang organisation |
| `prost`, `prost-types` (0.14) | `gargouille-sandbox-openshell`: the messages of OpenShell's protocol | tokio-rs organisation; what `tonic` is made to go with |
| `protox` (0.10), `tonic-prost-build`, tests only | `gargouille-sandbox-openshell`: the test that the committed code is what the protocol files give | `protox` reads protocol files in Rust, so that no machine needs `protoc`. One publisher (andrewhickman). Neither is built with the app |
| `reqwest` (rustls, no default provider) | `gargouille-source`: the HTTP client of every source kind, and of LLM providers' tests (`gargouille-llm`, which also parses a provider's URL with its `Url`) | Already in the graph through the updater, same version; the de facto Rust HTTP client. One publisher (seanmonstar, hyper's author) |
| `rustls` (ring) | `gargouille-source`: TLS for `reqwest`, verified against the system's trust store (internal certificate authorities) | rustls organisation; ring, as the updater already uses, so no aws-lc-rs and no OpenSSL. ring has no post-quantum key exchange, so rustls 0.23.48 deprecates its provider; the call is allowed where it is made |
| `rusqlite` (bundled SQLite) | `gargouille-store`: the local database | Two publishers; bundles SQLite so every platform has the same version |
| `rustix` (`process`), Unix only | `gargouille-sandbox-host`: signalling a program's process group (`SIGTERM`, then `SIGKILL`), so that stopping it ends every process it started; `gargouille-platform`: stopping the login shell's process group when it does not say its `PATH` in time | Bytecode Alliance; a safe API over the system calls (no `unsafe` on our side, unlike `libc`). Already in the graph (async-io, tempfile): no new crate |
| `rust-i18n` | `gargouille`: UI strings ([decision](decisions/0003-i18n.md)) | gpui-kit's own choice, maintained by Longbridge (gpui-component) |
| `semver` | `gargouille-update`: whether a version found is newer than the one waiting for the restart; `gargouille-sandbox-openshell`: whether a gateway is recent enough | Already in the graph through the updater, same version. dtolnay, who also maintains `serde` and `anyhow` |
| `serde`, `serde_json` | Plain types, configuration, JSON columns, LLM providers' listings of models and model calls (requests, answers, the JSON schema an answer is checked against); `serde` in `gargouille` too: `ui.toml` | The standard |
| `similar` (3) | `gargouille-ui`: the patch of a change an agent makes, and its counts | The standard Rust text diff, maintained by mitsuhiko (insta, minijinja). gpui-kit still uses 2, so both versions are in the graph |
| `sha1` (0.11) | `gargouille-gitlab`: the anchor GitLab's links give a file, its path's SHA-1 | RustCrypto, the same `digest` as `sha2`. `sha1_smol`, in the graph through `uuid`, has had no release since 2024 and one publisher |
| `sha2` | `xtask`: checking the pinned Mesa build; `gargouille-store`: prompts' payloads stored once per content; `gargouille-engine`: pictures kept under their content's hash, and the S256 challenge of a sign-in to a provider, and the hash a signed-in key's page is named by; `gargouille-github`: the anchor GitHub's links give a file, its path's SHA-256 | RustCrypto |
| `tempfile` (3), tests only | `gargouille-sandbox-openshell`: the folder the protocol's code is generated in, removed whatever happens | Already in the graph through the updater, same version; the standard for it |
| `thiserror` | Error types of library crates | The standard derive for `std::error::Error` |
| `tokio` | `gargouille-engine`: its runtime (network, timers, the blocking pool for SQLite); `gargouille-agent`: an agent's streams, the grace periods when it ends; `gargouille-sandbox`: the traits of a process's streams; `gargouille-sandbox-host`: processes and their pipes, files; `gargouille-sandbox-openshell`: connecting once; `gargouille-source`'s tests: the HTTP client against servers on the loopback interface; `gargouille-llm`'s opt-in live test (a real model call) | tokio-rs organisation |
| `tokio-util` (`compat`, `rt`) | `gargouille-agent`: tokio's pipes as the futures I/O traits the ACP SDK reads and writes; `gargouille-engine`: `CancellationToken` and `TaskTracker`, what a connection was doing cut and waited for | tokio-rs organisation; already in the graph |
| `tonic`, `tonic-prost` (0.14; `channel`, `tls-ring`, `tls-native-roots`) | `gargouille-sandbox-openshell`: the gRPC client of an OpenShell gateway | The standard Rust gRPC, on the `hyper`, `h2` and `rustls` already in the graph: seven more crates with `prost`. OpenShell's own SDK can't be used: Cargo refuses its optional SQLite dependency beside our `rusqlite`. Its tests add the `server` and `router` features, for a gateway in their own process, and `tokio-stream` |
| `toml` | `gargouille-engine`: `sources.toml`, `agents.toml`; `gargouille-llm`: `providers.toml`; `gargouille`: `ui.toml` | toml-rs organisation |
| `toml_edit` | `gargouille-engine`: changing `sources.toml` from the settings, and `agents.toml`; `gargouille-llm`: `providers.toml`; `gargouille`: `notifications.toml`; while keeping the user's comments, order and spacing | toml-rs organisation, like `toml`; shares its parser and writer crates |
| `tracing`, `tracing-subscriber` (`ansi`, `env-filter`, `fmt`, `registry`) | `gargouille`: the log, on stderr and in its file, at the level `RUST_LOG` says ([diagnostics](configuration.md#diagnostics)); spans in the engine, the store and the sources' HTTP client | tokio-rs; the logging the Rust async ecosystem uses. `env-filter` adds `matchers` only. The log file is set aside by size in our own code (`diagnostics::RollingFile`): `tracing-appender` rolls by time only, and `file-rotate` always brings a date-time crate and a compressor, for timestamped names and compression we do not use |
| `tray-icon` (0.28, `ksni`, no default features) | `gargouille-platform`: the tray icon and its native menu ([#100](https://github.com/gargouille-dev/gargouille/issues/100)): a status item on macOS, a notification-area icon on Windows, a StatusNotifierItem on Linux | Tauri's organisation (published by its bot), released within the year. Its `ksni` feature talks D-Bus (StatusNotifierItem, DBusMenu) from a thread of its own, so no GTK and no libappindicator (its default), which gpui does not run. Brings `muda` (menus, Tauri's too), `ksni` (one publisher, iovxw; Unlicense, a public-domain dedication allowed in `deny.toml`), `crossbeam-channel`, `keyboard-types`, `dpi`; on macOS and Windows only the `objc2` and `windows-sys` crates already in the graph |
| `windows-registry` (0.101), Windows only | `gargouille-platform`: the user's `Run` key, to start at login | Microsoft's, the safe API over the registry (no `unsafe` on our side). gpui still uses 0.6, so both versions are in the graph |
| `embed-resource` (3), a build dependency (used for Windows targets only) | `gargouille`: its build script compiles the icon into the executable ([packaging](packaging.md#the-icon)) | Already in the graph, same version: gpui's build embeds its manifest with it. Runs the Windows SDK's resource compiler; nothing of it is in the app |
| `win32job`, Windows only | `gargouille-sandbox-host`: a program's processes in a job object that kills them all when it is closed | The safe API over job objects (the `windows` crate's is `unsafe`), on `windows` 0.62, which gpui already uses; adds only `thiserror` 1. One publisher (Ohad Ravid), small and stable |

## Other inputs

| What | For | Pinned by |
|---|---|---|
| [Inter](https://github.com/rsms/inter) 4.1, Regular, Medium and SemiBold (SIL Open Font License, `crates/ui/assets/fonts`) | The app's font, so it looks the same everywhere, and the golden images' | The files in the repository |
| [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) 2.304, Regular (SIL Open Font License, `crates/ui/assets/fonts`) | The monospace font: identifiers, shortcuts, code | The file in the repository |
| [Noto Color Emoji](https://github.com/googlefonts/noto-emoji) 2.051, cut with `pyftsubset` to the reactions the sources offer, renamed Gargouille Emoji and given an empty `m` (gpui takes as a family only a font with one) (SIL Open Font License, `crates/ui/assets/fonts/GargouilleEmoji.ttf`, 33 KB) | Reactions drawn as colour emoji, the same everywhere but macOS, and the golden images'. Core Text refuses a font of colour bitmaps only, so on macOS reactions are in the system's Apple Color Emoji | The file in the repository |
| [Simple Icons](https://simpleicons.org) 15.22.0: the GitHub, GitLab and Jira marks (CC0), each in its source crate (`crates/<source>/assets/mark.svg`), with sample copies for the stories (`crates/ui/assets/samples`) | Where an item comes from, at a glance | The files in the repository |
| OpenRouter's glyph, from its [brand assets](https://openrouter.ai/brand) (its trademark; used as given, in its Ink and Cloud colours, never recoloured), `crates/llm/assets/openrouter.svg` | The mark of the "Sign in with OpenRouter" button and of the provider's row | The file in the repository |
| [OpenShell](https://github.com/ai-openshell/openshell) 0.1.15: its protocol files (Apache-2.0, `crates/sandbox-openshell/proto`, with its licence), unchanged | The client of its gateway ([sandboxes](architecture/sandbox.md#its-protocol)) | The files in the repository |
| [git-cliff](https://git-cliff.org) 2.14.2 | The next version and `CHANGELOG.md` ([releasing](releasing.md)) | `release-bot.yml`, installed by `taiki-e/install-action` (checksum) |
| Mesa 26.2.6 from [`gfx-rs/ci-build`](https://github.com/gfx-rs/ci-build) build31 | The renderer of the golden images | URL and SHA-256 in `xtask/src/visual.rs` |

