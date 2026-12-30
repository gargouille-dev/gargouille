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

- **`Workspace`** is a folder of the user's, a folder made for the session, a worktree of a clone, or a repository [in a sandbox](#in-a-sandbox) (`Workplace`, as asked). It is prepared before the agent starts, discarded when it does not start, stored in the write that creates the session, and removed just before the session is deleted:
  - a folder of the user's stays;
  - a folder made for it goes while empty: what the agent wrote there stays;
  - a worktree goes with its branch (one already gone is fine) and its snapshots, only when Gargouille created it: never the clone.
  - a sandbox goes with all it holds, and the session's refs in the engine's copy.
  A detached session keeps it.
- **`Checkout`** (`workspace::checkout`) is a session's git, wherever it is: snapshotted, compared, pushed from. What follows does not tell the two places apart.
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

- Git runs as a subprocess (no git library), found on `PATH` or `GitOptions::program`; in a sandbox, it is the sandbox's own. `Runs` starts either one; limits, redaction and errors are read above it.
- **A worktree** (`git::prepare`), as a `WorktreeRequest` asks: under the root of `GitOptions` (`worktrees/<name>`, on a new branch `gargouille/<name>`) at a pull or merge request's head (its ref, `GitAccess::change_ref`, fetched into a local ref) or at the default branch (`ls-remote`), or the clone itself. Nothing outside the root is ever removed: a path with `..` is refused, links are followed before checking.
- **The token**: Gargouille's own git (a clone, `clone_repository`, into `clones/<connection>/<repository>`; a fetch; a push) gets the connection's token only in that process's environment (`GIT_CONFIG_COUNT=5`, `http.<repository URL>/.extraHeader` = `Authorization: Basic`, `credential.helper` empty so that no credential helper is asked, `http.followRedirects=false` unscoped, for the forge's URL and for the repository's, the most specific URL git matches, so that no configuration lets the header follow a redirect to another host; an inherited `GIT_CONFIG_PARAMETERS` not given on; `GIT_TERMINAL_PROMPT=0`).
  - A connection that did not connect, or that is authenticated by a token and has none, is `NotConnected` and is never reached unauthenticated instead (one with `auth = "none"` is reached without a token).
  - It runs no repository hook, and redacts what git says.
  - The agent gets no token: its environment is Gargouille's, which holds none.
- For the app: whether Gargouille's git reaches a connection's repositories (`reaches_with_git`), the clones on this machine and the repositories to choose from (`local_clones`, `repository_choices`).

## In a sandbox

Where the provider's sandboxes have a disk of their own (`Capabilities::folders` is off), a session works in a repository there, and the engine reads its own copy (`git::sandboxed`).

```mermaid
flowchart LR
    forge[(forge)] -- "fetch, read token" --> copy[("the engine's copy<br/>copies/connection/repository")]
    copy -- "push, write token,<br/>on the user's click" --> forge
    copy -- "commits in,<br/>as the session starts" --> inside[("the sandbox's repository<br/>src/repository")]
    inside -- "commits out,<br/>at each turn's end" --> copy
```

- **In**: the commit the session starts from and the default branch (`origin/main`), with their history, in a new repository on the session's branch. Its `origin` is the forge's URL; its `user.name` and `user.email` are the user's, so that the agent can commit.
  - It is in `src/<repository>` of the workspace, not the workspace itself: that one may be the agent's home, whose files would be taken for the repository's.
- **Out**, when a snapshot is taken, a diff to now is read, or the user pushes: one commit holding the files (committed or not, ignored ones not), its parent the sandbox's `HEAD`. It is kept as `refs/gargouille/<session>/copied`.
  - Nothing crosses when the files and `HEAD` are the ones copied last; otherwise, only what the copy lacks. An agent may move its branch back, throw commits away or make its repository anew.
- **Stopped or gone** (`Error::SandboxAway`):
  - snapshots and their diffs are read from the copy;
  - a push takes the commit copied last, at the end of the last turn;
  - unsaved work and a diff to now are not known, and it is said.
- After a restart, the engine does not find its sandboxes again yet (#1174): it is as if they were gone.

**How they cross.** `git pack-objects` on one side, `git index-pack` on the other, joined by the engine through `Sandbox::exec`. Only objects cross. Rejected:

| | Why not |
|---|---|
| `upload-pack` and `receive-pack`, through git's `ext` transport | It makes git run a command line, and that command would need a way back to the engine, which holds the call |
| The same through a local port | Any program of this computer could connect to it |
| `git bundle` | The same packs, with a file to write on each side and refs named by the sandbox |

**No token enters it.** Git run in a sandbox refuses one (`Runs` of `Sandboxed`), and what is given to it holds none: the URL is the connection's, the token is in the environment of this machine's git alone.

**What comes out is not trusted**: the agent may have written anything there, and replaced git itself.

| What | Why it does nothing here |
|---|---|
| Hooks, configuration, attributes' programs, remote helpers | They are not objects: they never cross. Here, git runs in the copy, configured by Gargouille; a diff runs no program |
| Refs | None crosses. A commit's id does, once it reads as one, and goes under a name made here |
| Broken or missing objects, paths that escape (`..`, `.git`), an odd `.gitmodules` | `index-pack --strict` refuses the whole pack. The copy has no working tree: nothing of it becomes a file |
| Submodules | A submodule is an id in a tree: nothing here follows it |
| Too much, too long | 1 GiB compressed and 5 minutes each time (15 to give it the repository), then it is ended and said |
| Numbers, parents and base of the snapshots | They are the engine's, in the copy |

What stays the agent's word: what its files and commits are, and what is unsaved. An agent that lies about them hides its own work, as it could by not doing it.

- What was refused, or cut short, may leave a partial file in the copy: git's own maintenance clears it after two weeks, as for any fetch.
- The bound is on what crosses each time: neither what it takes once uncompressed, nor all a session copies over time.
- The sandbox's image needs `git`, `sh`, `cp` and `rm`.
