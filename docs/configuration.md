# Configuration

The files the user edits are in the config directory (`~/.config/gargouille` on Linux,
`~/Library/Preferences/dev.gargouille.Gargouille` on macOS, `%APPDATA%\gargouille\Gargouille\config`
on Windows). Each has a required `version` ([guidelines](guidelines.md)). A new key keeps a file's
`version`: an older Gargouille logs it and leaves it in the file. A new value of a key (a theme, a
mode), or any other change, bumps it: an older Gargouille then says the file is a newer one's,
instead of one it cannot read.

Gargouille keeps how the window was left in the state directory (`~/.local/state/gargouille`
on Linux, `state` in the data directory on macOS and Windows): `ui.toml`. It is the app's, written
by it; it has a required `version` too.

## `sources.toml`

[sources.toml](configuration/sources.md): the connections to forges and trackers and the feeds read through them; changed by the settings window; Jira notifications.

## `agents.toml`

[agents.toml](configuration/agents.md): the coding agents a session can start with, over the ones Gargouille knows.

## `providers.toml`

[providers.toml](configuration/providers.md): the LLM providers (where a model is reached, in which API forms) and `[models]`, the model of Gargouille's own calls.

## `notifications.toml`

[notifications.toml](configuration/notifications.md): background mode, starting at login, the tray icon; changed by Settings › Notifications.

## `settings.toml`

[settings.toml](configuration/settings.md): where new sessions' folders are made, how the windows look, whether the app updates itself; changed by Settings › Agents, Settings › Appearance and the version's menu.

## `ui.toml`

[ui.toml](configuration/ui.md): how the window was left (side panel width, collapsed list, dismissed notices, open tabs); the app's own file, in the state directory.

## Clones and worktrees

[Clones and worktrees](configuration/clones.md): where repositories are cloned and sessions' worktrees made.

## Diagnostics

[Diagnostics](configuration/diagnostics.md): the log, its level (`RUST_LOG`) and its file.
