# The engine: where sessions work, and git

Read this to work on a session's folder or worktree, clones, snapshots, links to pull or merge requests, and pushing (`gargouille-engine`, `workspace` and `git`). The app side is in [session views](session-views.md).

A session goes through four modules, each importing only from those below it (`cargo xtask check-layers`):

| Module | What it knows |
|---|---|
| `agents` | The session's agent: started, prompted, closed ([agent sessions](engine-agents.md)) |
| `workspace` | Where the session works, and the life of that place |
| `git` | Running git, worktrees, clones, the forges' tokens; no session's life |
| `session` | What is read of a stored session: its home (`home`), what its agent said (`said`) |

## `workspace`

- **`Workspace`** is a folder of the user's, a folder made for the session, or a worktree of a clone (`Workplace`, as asked). It is prepared before the agent starts, discarded when it does not start, stored in the write that creates the session, and removed just before the session is deleted:
  - a folder of the user's stays;
  - a folder made for it goes while empty: what the agent wrote there stays;
  - a worktree goes with its branch (one already gone is fine) and its snapshots, only when Gargouille created it: never the clone.
  A detached session keeps it.
- **One work at a time per session** (`Workspaces::lock`): a turn's end is done before the next turn starts, and before its snapshots or links are read.
- **Snapshots at a turn's end**, after the agent's idle state was written: under `refs/gargouille/<session>/<n>`, without touching `HEAD`, the index, the working tree or a branch (a temporary index: `add -A`, `write-tree`, `commit-tree` on the previous snapshot, `update-ref`).
  - The first is on where the session started (its worktree's `HEAD` then, `refs/gargouille/<session>/base`), so what the agent commits in its first turn is in it.
  - None when nothing changed since the previous one or that base (`snapshots`, `snapshot`, `snapshot_diff`).
  - Each one written is published as a `Changed::Snapshot` of the session (a change of no write, at the store's current revision, never recorded: a snapshot is a git ref), before the session's lock goes.
- **Snapshots of background work** (`workspace::background`; ACP v2, an agent that reports its list): while a session is idle, an ending (a listed tool call's final status, a listed terminal's exit status, a listed child told idle, an item leaving the list, the list emptying) snapshots it the same way, under the same lock.
  - Endings close together are one batch, snapshotted once 500 ms after its first (one per session that often at most).
  - A turn starting cancels it (its end snapshots the worktree); one while the agent works on its own waits until it tells idle.
  - Nothing for an agent speaking v1, one that never listed its work, one whose list is not known, or a session without a worktree.
- **Links** (`workspace::links`), in git or not: the items the turn worked on are read as it ends (the agent may go on by itself while its end is dealt with: what it does then is offered when that ends) and, before the snapshot, offered for linking, never linked.
  - The pull or merge requests its tool calls name (each source's `find_references`, on their content and input), 10 at most a turn.
  - The items of any kind the agent names in its last message, none when it names more than three, but for a stack of changes, one item whatever it holds (tool calls alike). A message naming up to twenty has those not stored read from their source to find it, its number not saying it is one; the changes of a stack the session has are never offered beside it.
  - One not stored is read from its source first, which tells an issue from a pull request, once the session's lock is released; one that cannot be read is not offered.
  - A push alone offers nothing: a clone's worktrees share their remote-tracking refs, which do not tell whose push moved them.
  - The same once a follow-up of the agent's own ends (`agents::work`).
  - Stored, published as a `Changed::Session`, linked or dismissed by the user (`session_links`, `link_item`, `dismiss_link`).
- **`push`** (`workspace::push`), on the user's click: the worktree's `HEAD` to a branch at the source (never forced), then a pull or merge request opened through the source's connector (`open_change`) when asked; both logged in the write log (about the repository, the second a follow-up of the first), the one opened linked to the session.
- For the app: a session's repository's default branch (`default_branch`), what deleting it would lose (`unsaved_work`), a diff larger than git's output is read told apart (`GitTooLarge`).

## `git`

- Git runs as a subprocess (no git library), found on `PATH` or `GitOptions::program`.
- **A worktree** (`git::prepare`), as a `WorktreeRequest` asks: under the root of `GitOptions` (`worktrees/<name>`, on a new branch `gargouille/<name>`) at a pull or merge request's head (its ref, `GitAccess::change_ref`, fetched into a local ref) or at the default branch (`ls-remote`), or the clone itself. Nothing outside the root is ever removed: a path with `..` is refused, links are followed before checking.
- **The token**: Gargouille's own git (a clone, `clone_repository`, into `clones/<connection>/<repository>`; a fetch; a push) gets the connection's token only in that process's environment (`GIT_CONFIG_COUNT=5`, `http.<repository URL>/.extraHeader` = `Authorization: Basic`, `credential.helper` empty so that no credential helper is asked, `http.followRedirects=false` unscoped, for the forge's URL and for the repository's, the most specific URL git matches, so that no configuration lets the header follow a redirect to another host; an inherited `GIT_CONFIG_PARAMETERS` not given on; `GIT_TERMINAL_PROMPT=0`).
  - A connection that did not connect, or that is authenticated by a token and has none, is `NotConnected` and is never reached unauthenticated instead (one with `auth = "none"` is reached without a token).
  - It runs no repository hook, and redacts what git says.
  - The agent gets no token: its environment is Gargouille's, which holds none.
- For the app: whether Gargouille's git reaches a connection's repositories (`reaches_with_git`), the clones on this machine and the repositories to choose from (`local_clones`, `repository_choices`).
