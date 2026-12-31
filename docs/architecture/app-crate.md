# The app crate (`gargouille`)

Read this to find where something lives in the desktop app: its modules and what each does. The bridge to the engine is explained in [the bridge](bridge.md).

The app: setup (identity, fonts, theme), commands and key bindings, the main window, `gargouille update`; strings in `locales/ui.yml` ([decision](../decisions/0003-i18n.md)).

## Layers

Each folder of `crates/gargouille/src` is a layer, and imports only from those below it. `cargo xtask check-layers` reads them from the folders:

| Folder | What goes there | Its modules import each other |
|---|---|---|
| `app/` | What runs: starting, the main window, the background, the tray, updates | one way |
| `shell/` | The window's frame and what is around its pages: tabs, palette, status bar | it is one module |
| `pages/` | What a tab, a list or a dialog shows | never |
| `parts/` | What the pages are made of, needed by several of them | one way |
| `state/` | The engine running, its bridge, the models the pages draw, the stores of what the settings change | it is one module |
| `config/` | The app's files: where they are, what each says | one way |
| `common/` | What knows nothing of the app: words, times, links, threads, actions | it is one module |

- **`lib.rs` is above them all**: it starts the app, and re-exports the few names used everywhere (`Setup`, `text`, the actions).
- **A page knows no other:** the shell puts them together, and what two of them need is in `parts`.
- **`parts` or `gargouille-ui`?** A component that knows nothing of the app is `gargouille-ui`'s; a part reads the app's state and opens things.
- **One way** means no two modules depend on each other, even through others. When two need the same thing, it goes to a layer both reach.
- **Import a module, not its layer**: `use crate::parts::item_menu::…`, never `use crate::parts::*` nor `use super::*` to reach a neighbour, except where the layer is one module.

## Modules

### `app/`

- `workspace` (the main window's content: the frame of the engine that runs, or why none does, the settings over it, how the user left the window; it keeps the settings' stores, whatever the engine).
- `background` (what runs, window or not: the engine (`state`'s `EngineRunner`, which the window follows too), the system notifications and their clicks, the main window opened and closed, quitting; closing the window keeps Gargouille running or quits as `notifications.toml` says, the first close asks; quitting, or restarting into a newer version, asks first while agents work; another Gargouille started asks this one to open its window; the tray icon, its menu following the inbox and the sessions).
- `live` (`gargouille-ui`'s item directory and reference resolver on the engine: live item chips in text, what the link one is made from points at in words, their menu and opening them at what their link points at, `@` suggestions; an item named but not held, a linked item or a reference, read by its key once the asks settle, a few at a time).
- `tray` (the tray icon's menu: what needs the user, each item's own submenu, the agents working, pausing notifications, sync, open, quit).
- `keymap` (the keys of the app's actions and of the pages', the menu of the platforms that have one; the actions themselves are in `common::actions`, for every layer to dispatch).
- `source_kinds` (the forges this build knows, the one place that names them; the app gives them to `setup`).
- `diagnostics` (what Gargouille logs and where: stderr and a size-capped file, at the level `RUST_LOG` says; nothing secret).
- `update` (`gargouille update`, the updater from the command line: [updates](../updates.md)).

### `shell/`

- `shell` (the window's frame H: the title bar with what opens the settings, the rail of places, the place's list, the open tabs, the status bar; `gargouille-ui`'s `AppFrame`; each tab a page (`Document`): its conversation in the reading column, or where it starts (`ConversationStart`: what the agent reads as removable chips, the agent and where it runs under the composer, things to ask; the first message starts the session about the item), and a margin beside it, always shown: the linked items on top, the chosen one under them, its header not naming it again while a row does; the item alone when it links nothing; the tabs of the frame before come back, each waiting until it is selected to be read (`waiting`)).
- `status` (what the status bar says).
- `update_notice` (a newer version in the title bar: its download, "Restart to update", a failure and trying again: [updates](../updates.md)).
- `version` (the version at the end of the status bar, its menu, and how this copy is updated: [updates](../updates.md)).

### `pages/`

- `inbox` (the Inbox place's list: the engine's items in groups that fold, by care: Needs me, Later, and Done (what is done or not for the user, folded at first); when a model briefs the items (`InboxList::briefs_on`), sorted by the agent: an item that needs the user listed once its brief placed it, the header's spinner saying how many are being sorted (#583), a row whose brief failed marked so; Needs you (open), For your information (what can wait, and what a brief says is only worth knowing), Dismissed (what a brief says needs nothing of you, and what the rules ruled out: how many, on an (i) icon's tooltip), Done; a move by hand wins over the brief, and is recorded as correcting it; each group with its count, a page of rows at a time; one tab stop, the arrows through the open groups, a row's menu (Shift+F10) opening it, moving it to Needs me or Later or marking it done or not, as N, L and D do on the row selected: a move by hand holds until the source changes the item; Ctrl+F (Cmd+F on macOS), while the inbox is shown, puts the focus in its search, opened if it was not, its text selected, and the palette lists it as a command (#809)).
- `views` (the Views place: the views and how many items each keeps, a view in a tab of its own, as a list or a board, and the form that makes or edits one).
- `sessions` (the Agents place's list of sessions, a session's tab: its conversation drawn with `gargouille-ui`'s turn components, its agent, folder, state and actions (rename, mark done, close, delete) in the page's head, the composer with the agent's model on its own picker and every other config option in one grouped menu (choices as titled sections, switches after them, following the options the agent adds or removes), slash commands and context usage, its background work on a strip above the composer (folded at first: what runs and its count; open, each item's state, stopped when it allows it, a terminal's output read when opened), permission requests and questions answered through the engine; its details: usage and cost, its sub-agents (each opens in a tab of its own); for a session working in git, where it works (its worktree, branch, clone and snapshots), its changes (`SessionChanges`: the diff between two of its points, where it started, a snapshot or now, file by file with its counts and its patch, from where it started to now at first; too large to read said so) and pushing its worktree, opening a pull request when asked (a form, on the user's click); the items linked to it in the margin, those its turns worked on offered first, each linked or dismissed by the user; a new session's draft (nothing exists until its first message starts it; closed before, it leaves nothing; under its composer, its agent and where it runs, found by typing: a scratch folder, one of the user's clones, or a connection's repository cloned under the first clone root, by its forge's host, when the first message is sent, then a new worktree or the clone itself; its head says the same as a session's), an item's start the same, through one `SessionStart` (no form: its agent and where it runs under its composer, its repository preselected, its clone else to clone, at its pull or merge request's head; its first message, or review comments for an item with no session, starting it by `Engine::start_with_message`; while it starts, the message and the card of its steps are in the chat (`start_steps`); failed or stopped, the message is back in the composer, the card over it until the next start; its tab closed meanwhile, nothing is left), renaming, marking done, closing and deleting one).
- `review` (a pull or merge request's review in a tab of its own: its files, its changes with their threads and the user's drafts, the commits covered, the review submitted; at the file, the commit or the comment a link points at when one does (`review::pointed`)).
- `settings` (a dialog over the window, `SettingsDialog`: the tree of its pages, made of what `navigation` says there is, a search over it (`search`: the names of pages and settings and their other words, never a value), and the page chosen in it, the setting found marked; each page lists its settings (`Setting`: its id, title and other words), which its rows are drawn from; the workspace keeps it, so it stays open over an engine that could not start and one that does; connections, their tokens, feeds and default views, each shown or hidden by a switch, hidden too from its view's menu; Notifications: background mode, starting at login, the tray icon, pausing notifications, and what the desktop refused; a connection of a kind that acts has a write token of its own, added, replaced and removed in its page, kept under `<id>:write`; its test says, per token, who it signs in as, what it may do and the scopes it lacks). `pages` has each page as a view of its own, with its dialogs: it collects what it shows, then draws it; it is given the stores it is of, asks them what it shows once per engine, and says what a change went wrong with. `Stores` holds them together for the dialog, whose tree and search read them. `components` has what the pages share.

### `parts/`

- `item` (an item in a tab's margin, at the comment a link points at when one does (`pointed`): its header with Done and Open in the browser (no session starts from it: an item's conversation starts in its tab's column, or from a view's preview), its sections drawn with the design system's item components; its brief, when the model wrote one, on top of the tab's reading column (`Brief`: its title, body and why, its suggested actions done as the panel's buttons do them, outward ones asked first, 👍/👎, each recorded through the engine), and on its inbox row after where it is, or what the rules found when there is no model).
- `item_list` (what the lists of items share, the inbox's and the views': what a row says of its item, several chosen at once and the bar acting on them all).
- `item_menu` (the one menu of an item, wherever it is named, a row, a linked item or a chip: Open; Open in the browser and Copy link, about the link that names it when one does, else its page; linking it to the session or not; the inbox's moves; Mark done or not).
- `images` (`gargouille-ui`'s Markdown image loader on the engine: `Engine::image` reads, the app decodes off the UI thread at the size each draws at, only near the screen, and keeps them decoded, bounded, the view that asked drawn again once one comes; one that fails says why; activating one waiting to be asked for reads it in place, one here opens it in the browser).
- `tell` (what went wrong with what the user asked, in a notification: `state` knows no window).
- `pointed` (what the item's panel and the review say of what a link points at when it is not there).

### `state/`

- `updates` (`Updating`: how this copy gets its new versions, for every window; where the app updates itself, `gargouille-update`'s `UpdateState`, following `settings.toml`: [updates](../updates.md)).
- `state` (the engine started, tried again if it could not, and let go of, `EngineRunner`; the bridge to it, see [the bridge](bridge.md); the coding agents, `AgentsStore`: `agents.toml`, their programs, what each said of itself, their secrets; the AI providers, `ProvidersStore`: those the engine lists, what a test of each found, the model of Gargouille's own calls, a sign-in under way; the connections, `ConnectionsStore`: `sources.toml`, which tokens the keychain holds, who they sign in as, what is wrong with each; it gives each change to the running engine, which takes it, or says that none runs to take it. A store knows no window, and returns what went wrong for the page to say).

### `config/`

- `setup` (files, keychain, and the source kinds it is given).
- `notifications` (`notifications.toml`: what closing the window does, the tray icon, starting at login).
- `shared_notifications` (that file shared by the background, the tray and its settings page, with a pause and what the desktop allows: running with no window, starting at login).
- `ui_state` (`ui.toml`: how the window was left: the side panels' width, the list collapsed, the notices dismissed, the open tabs).
- `open_tabs` (what each open tab shows, as `ui.toml` keeps it).
- `app_settings` (`settings.toml`: where new sessions work, where the user's clones are looked for, how the windows look, the order a discussion reads in).
- `shared_settings` (that file shared by every window, one writer; its look applied to all of them, and the desktop's light or dark and reduced motion followed).
- `toml_file` (the rules `notifications.toml` and `settings.toml` follow, once: the version checked first, a refused file never written over, the user's comments and unknown keys kept).

### `common/`

- `common` (what knows nothing of the app's state nor of its pages: `words`, the UI's strings, times and sizes in words; `links`, what a click may open; `threads`, what the UI thread does not wait on; `files`, writing a file whole; `actions`, what the user can ask the app for from anywhere).
