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


## Pull requests

| Rule | Enforced by |
|---|---|
| Every pull request gets an adversarial review before it merges: a reviewer who assumes the change is wrong, reads and runs the code rather than the description, and reports each finding with its location, a failure scenario and how it was confirmed | review, linked from the pull request |
| A finding is fixed in the pull request that introduced it, not in a follow-up; a stacked pull request is then restacked and reviewed again | review |
| Green CI is necessary, not sufficient: a pull request merges when the checks pass **and** the review has no open blocker or major | review |
| A description claims only what was checked: the tests that exist, the commands that were run | review |
