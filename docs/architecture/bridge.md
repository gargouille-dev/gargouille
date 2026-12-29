# The desktop and the engine: the reactive bridge

Read this before any app screen or any change to how the app reads the engine: threads, rounds, lists, open items, notifications, the window and the status bar. Topics that build on it: [text, images and people](live-text.md), [palette](palette.md), [session views](session-views.md).

The engine runs on its own threads; the desktop never waits on it on the UI thread, and owns
no async runtime (`cargo xtask check-deps`).

```
engine.changes() ──▶ one task (state::Bridge): collect what arrived, ask the engine for the
                     touched lists, open items and open sessions in ONE read of the store
                     (`Engine::round`: one transaction, one revision), then apply them all in ONE update:
                       ├ LiveQuery (a list: the inbox, done too; each search of it) ── rows replaced ─▶ notify
                       ├ ItemModel (an open item, one each)     ── view replaced ─▶ notify
                       ├ LiveItems (an Entity<ItemSnapshot> per item, from the same rows;
                       │            the reference context)      ── changed ones replaced ─▶ notify
                       ├ SessionList (the sessions, agents)     ── rows replaced ─▶ notify
                       └ SessionModel (an open session, one each) ── entries from `from_seq` replaced ─▶ notify
engine.agent_events() ──▶ what each agent says it is doing (running, needs you, idle) ─▶ rows, open sessions
```

- **A round is one state of the store.** `Engine::round` reads everything a round applies (the
  inbox, its searches, the views and an open view's items, items by their key, what texts are
  read against, the open items, the sessions' list, sub-agents and open windows) in one
  `Store::read`, which is one SQLite read transaction: a write landing meanwhile is in the next
  round, never in an item's tab before its row (#675). The rules, the briefs and the pictures
  kept are applied after it, off the blocking pool; the feeds' entries are read once for every
  list and item of the round. It is the engine's one path: `Engine::inbox`, `item`, `view`…
  are rounds asking for one part. Each part has its own result (a transcript that does not read
  fails its window alone). Each model keeps the revision what it shows was read at, and drops an
  answer read earlier: a tab's, a view's or a search's first read, made on its own, never
  replaces what a later round applied. `agents.toml` is no store state: read beside it.
- **Lists hold plain rows** (`state::Row`, strings converted once). A list view observes its
  `LiveQuery` and groups its rows when it changes, never while rendering. The inbox's
  `LiveQuery` holds every item, done or not (`InboxQuery { include_done: true }`): its view
  sorts them into its groups (`state::Group`), and draws only the open groups' rows, a page at a
  time (`inbox::PAGE`, "Show more" for the next). Searched (its header's Filter), the inbox shows
  a `LiveQuery` of its own (`Bridge::search`, an `InboxQuery` with a `gargouille_engine::Search`):
  the engine matches the stored items (in memory, over the rows it merges anyway, qualifiers
  and all), and the bridge reads it again with the inbox until the view drops it. The command
  palette searches every stored item instead, through the full-text index (below). The views' filter field parses with the same `Search`, over the
  items the view already holds.

- **The engine lives as long as Gargouille:** a change of the connections is given to it
  ([connections taken live](engine-sync.md#connections-taken-live)), so tabs and what they hold are
  never made anew. It comes back as `Changed::Connections`: the round reads again the lists, what
  texts are read against and every open item (what may be done on it), asks again for the items named
  and the details and reviews that could not be read, then the bridge emits `ConnectionsChanged`, on
  which the images that could not be had are asked for again. A model that keeps something of a
  connection follows this; none waits for a new engine. What fails after a change, asked before it, is
  asked again too: a refusal says something of the connections there were.

- **An open item is one `Entity<ItemModel>`**, shared by every panel showing it; it is dropped
  with the last panel. Opening it reads it, then asks the source for its details, which come
  back as a change.
- **Views never write data:** they call the engine (`mark_done`, `reopen`, `perform`), and see
  the result through the bridge. "Done" in the item panel and the inbox row moving to Done
  happen in the same update.
- No entity is created while rendering: panels are created by the click that opens them.

- **Telling the user:** the engine dedupes the new items that need the user (`notified`, across
  restarts); the bridge emits each as an `Interrupt`, and so each request an agent opens in a
  session (once per request id), and counts the requests until they close (or their turn ends).
  Only while the user is away from the window (`Window::is_window_active`) does the window post
  one to the system's notification center; a click brings the window forward on the item's tab,
  or on the session's (its item's tab, when it shows it). In the window, the inbox and the
  sessions show it already. The window's title counts what needs the user (`Bridge::needs_you`:
  items in Needs me, not done, and the agents' open requests), as `Gargouille (3)`: gpui offers no
  dock or taskbar badge.

- **The window** is frame H (`shell`): the rail's places (Inbox, Agents, Views) change only the
  list beside it; the tabs are the same in every place, and anything opened is one (opening an
  item again brings its tab forward). The list's width (`SidePanelWidth`) is saved in
  [`ui.toml`](../configuration.md#uitoml) once a resize stops; what is chosen shows in the open tab's
  margin. The open tabs are saved there too: the shell tells the workspace when they change
  (`TabsChanged`), and the next frame starts with them. A tab not selected yet holds no entity and
  reads nothing: its name comes from the lists the bridge keeps.

- **The status bar** follows `engine.status()`: reading or when last read, the first problem and
  how many others, offline sources, each connection's quota, and "Read now"; at its end, the version running.

- **What the stacks shown hold** (`LiveItems::stack`) is asked for by the views that draw them, read
  through `Engine::stacks`, then again in the round of a change of a stack's details; the stack's
  picture (its chip's words, its card's bar) changes with it.
