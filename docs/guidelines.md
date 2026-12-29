# Guidelines

Where a tool can enforce a rule, it does; the column says which.

| Rule | Enforced by |
|---|---|
| No `unsafe`, anywhere ([decision](decisions/0001-no-unsafe.md)) | `unsafe_code = "forbid"` |
| Every public item is documented | `missing_docs = "deny"` |
| Clippy `all` and `pedantic`; an exception is listed in `Cargo.toml` with its reason, not as a scattered `#[allow]` | clippy `-D warnings` |
| Updates over HTTPS only: never `dangerous_insecure_transport_protocol` | clippy `disallowed-methods`, a test on the `Config` ([updates](updates.md)) |
| No configuration or test hook from environment variables, but `RUST_LOG`, the log level ([diagnostics](configuration.md#diagnostics)) | clippy `disallowed-methods` (`std::env::var*`), one `#[expect]` where `RUST_LOG` is read |
| Formatting | `rustfmt` (`max_width = 120`) |
| The backend crates never depend on gpui ([architecture](architecture.md)) | `cargo xtask check-deps` |
| The app's folders are layers, each importing only from those below it ([the app crate](architecture/app-crate.md#layers)) | `cargo xtask check-layers` |
| The engine depends on `gargouille-sandbox`, never on a provider; a provider never on the engine; `gargouille-sandbox` on no other crate of ours ([sandboxes](architecture/sandbox.md)) | `cargo xtask check-deps` |
| A session's modules in the engine go one way: `agents`, `workspace`, `git`, `session` ([workspaces and git](architecture/engine-git.md)) | `cargo xtask check-layers` |
| A maintained crate over our own code | review, [dependencies](dependencies.md), `cargo deny` |
| Every configuration file has a required `version`: a file without one is refused, a newer one is refused with "written by a newer Gargouille"; additive changes keep the version, breaking ones bump it; unknown keys are warnings, not errors | the parsers' tests (`sources.toml`: `SOURCES_VERSION`; `agents.toml`: `AGENTS_VERSION`; `ui.toml`: `UI_STATE_VERSION`) |
| One crate per capability once its state and boundary merit it; no catch-all `shared` crate; group by capability, not by `models/`, `views/` | review |

## GPUI

From the [gpui-kit Coding Guides](https://gpui-kit.com/docs/coding-guides).

| Rule | Enforced by |
|---|---|
| No `px(…)`, `rems(…)` or raw colour (`rgb`, `rgba`, `hsla`): sizes from the design tokens ([design](design.md)), colours from theme roles (`cx.theme().border`) | clippy `disallowed-methods`, `cargo xtask check-ui` |
| A view owns its background work: it stores the `Task` (dropping it cancels it) and shows a failure as state | clippy `disallowed-methods` (`Task::detach`, `detach_and_log_err`); one-shot work may detach with an `#[allow]` and its reason |
| Components are `RenderOnce` builders implementing `Styled` (and `ParentElement` when they hold children) | review |
| Every component renders with an element id and an accessibility role; a label when it has a name | review |
| One version of each gpui crate: gpui-kit pins them | `cargo xtask check-deps` |

