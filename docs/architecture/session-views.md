# Agent sessions in the app

Read this to work on the Agents place, a session's tab, the composer and its attachments, a session working in git, or a review tab (app side: `state::sessions`, `sessions`, `review`). The engine side is [agent sessions](engine-agents.md) and [git](engine-git.md); the model is the [bridge](bridge.md).

- **Agent sessions** are stored like the inbox's data: a list of sessions follows `Changed::Session`,
  an open transcript `Changed::Transcript` (key: the session's number), both published once per
  batch the engine writes; what the agents stream live is on `engine.agent_events()`. An open
  transcript reads a window (`engine.session_window`: its last entries, earlier ones as the user
  scrolls up), never the whole transcript again: a transcript's change says from which entry on
  it changed (`from_seq`), and the transcript reads the entries from there (`Window::From`),
  which replace its own from there (a plan removed is gone). The checklist the agent is on comes
  with every read (`Transcript::plan`, `Reader::session_plan`: the one that changed last, wherever
  its entry is, until every step is done and the user writes again): it shows on its card above
  the composer (`sessions::plan`), never in the conversation, where a Markdown plan stays. In the app (`state::sessions`), the
  task applying changes also reads an opened session's first window (`Window::Last`), so no
  change is applied before it nor missed; a change before the first entry held is read from that
  entry; the list (`SessionList`) is read again on a `Changed::Session` only. An open session is
  one `Entity<SessionModel>` shared by every view; its tab (`sessions::SessionPanel`) builds its
  rows when the model changes and tells the conversation's scroller which rows changed (rows
  both old and new start and end with stay, so the reader's place stays; earlier entries read
  keep the reader on the row they were on, and one scroll to the top reads one page). What an
  agent is doing is not stored: the bridge follows `engine.agent_events()`' states; when some
  were missed (the channel lagged), the sessions still said to run or wait are read again (an
  open request in their transcript: waiting; otherwise not known). A tool call's body is read when the
  user opens it (`engine.tool_call_content`), a prompt's image when it is shown
  (`engine.prompt_content`). A session's composer takes attachments (an image pasted, files
  dropped or picked in the system's file chooser:
  `sessions::attachments`); each chip says how it will go, or what keeps it from going, before
  sending (`Attachment::delivery` with `engine.prompt_support`, asked each time an agent is
  attached; a file looked at off the UI thread as the engine reads it, `look_at_file`: its size,
  whether it is a file, whether its bytes are an image, its thumbnail drawn only then; a pasted
  image of a type models do not take converted to PNG; the first attachment past what one message
  holds said so), and Send is blocked, saying why (`Composer::send_blocked`), while one cannot
  go. The composer's message is taken (`ComposerState::accept`) only when it goes; a turn or a
  question waited for refuses it, left in the field. Every message goes with `engine.send_with`
  (the text, the blocks given with it, an item's first message's context or review comments,
  then the attachments); a prompt the engine refuses before anything went (`Error::Attachment`,
  `Error::Prompt`, `Error::NotRunning`) gives the message back to the field as it was written,
  mentions and all (`ComposerState::restore`), and the chips back, each file looked at again.
  A message's attachments show as chips under it (an image's thumbnail read with
  `engine.prompt_content`), after a restart too.

- **A session's margin** shows one item at a time, each with its own panel and scroll place: the
  linked items on top, the chosen one under them. A link to a comment clicked in the conversation
  shows it there when the margin lists its item, else in the item's tab
  ([live text](live-text.md)).

- **A stack of changes in a margin** is one row, how far it is and its checks' worst state on it.
  Its changes have no row, linked or offered on their own too (`listed_in`, `Known::holds`), but
  the tab's own item. Chosen, it shows what it holds under the list (`StackBody`); one of its
  changes chosen there, or clicked in the conversation, takes that place, the stack's row still the
  one chosen. Over a change, the shell draws a `StackStrip`, not its panel: the panel is another
  one for each change, and the keyboard's focus stays on the strip. It shows over any change of a
  stack, linked or not, as the change's details say (`Section::InStack`)
- **What a session's row says** (its config options, commands, usage, background list) changes
  without an entry: its `Changed::Transcript` has no `from_seq`, and an open session reads its
  row alone (`Window::Last(0)`). Each read of an open session whose background list names tool
  calls or terminals also reads their entries (`engine.background_entries`), wherever they are in
  the transcript; a terminal's output is read only while the user has it open
  (`engine.terminal_output`), shown as text (its control sequences dropped, its end only). A
  session's sub-agents (`engine.subagents`) are read with its first read and on a
  `Changed::Session` of it or of a session not in the list (a sub-agent's); an open sub-agent's
  session is kept current by its parent's read, never by the list, which holds the top level only.
  Each is read with its plan and whether it changed since the user last wrote to its parent
  (`SubagentProgress`): `sessions::subagents` draws from them the card above the composer (at
  work, waiting for the user, or failed and not opened yet; those done are counted), the details
  every one, the background card none.
  A sub-agent's tab has no composer (it takes no prompt) and offers no close, delete or resume; it
  is cancelled only while its parent says it may be.

- **A session working in git** (`state::SessionModel`, shared): where it works is read once
  with its first read; its snapshots and links with it; its links again on a `Changed::Session`
  of it (a link offered, linked or dismissed), its snapshots on a `Changed::Snapshot` of it (the
  engine publishes one for each snapshot written, at a turn's end or when background work ends
  while idle, whoever prompted), everything when changes were missed. A diff
  between two points is read once per pair (`engine.snapshot_diff`), split by file away from the
  main thread, and kept (the last few); those to now are read again once the snapshots change, or
  when the user asks. Pushing and linking are the user's clicks, through the engine; what they
  change comes back through the bridge.

- **A review** (`review`, `state::ReviewModel`, shared per pull or merge request) reads the
  change's changes over the range picked when its tab opens or the range changes
  (`engine.review_changes`), each file's patch made ready off the main thread; its drafts and
  viewed files again on a `Changed::Review` of its item (or when changes were missed). The verdicts
  it offers are the item's actions', from its `ItemModel`, whether a tab shows the item or not.
