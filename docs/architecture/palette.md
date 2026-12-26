# The command palette and searches at a source

Read this to work on the palette's search (the store's full-text index) or a search asked of a source. The engine call is a round's part, see the [bridge](bridge.md).

- **The command palette searches the store, and a source only when asked** (#686).
    `Engine::palette_search(text) -> Handle<PaletteResults>` lists `PALETTE_ITEMS` (20) at most, each
    a `PaletteItem { item, found }`:
    - a link pasted, as a source kind reads it (`SourceKind::parse_link`), gives its item alone
      when it is stored (`PaletteMatch::Link`), and itself either way (`PaletteResults::link`, with
      what it points at: the item opens there, or its review when that is on the code); when it is not stored, nothing is read: `read_item`
      reads it when the user opens it (as `fetch_item` does, but asked whatever failed or was
      missed lately, and joining a read of the same key in flight rather than refused by it: the
      user asked);
    - otherwise the stored items whose reference, as their kind writes it, is the text come first
      (`PaletteMatch::Reference`: `acme/widget#12`, `!88`, `KEY-12`, whatever the case; `#12` of
      any repository; a bare `12` is text), then the full-text index's matches
      (`PaletteMatch::Text { field, snippet }`: the first field matched, `SearchField::Title`…
      `Comments`, and that field around the match with its byte ranges marked).
    The index (`item_search`, SQLite FTS5) is cache: wiped with it, written by `put_item` and
    `put_details` in their own transaction, so it is never behind the items, and only when the
    text it holds changes (an update time, a state, running checks write nothing: FTS5 rewrites a
    whole row on any update). Comments include reviews' summaries. Each word typed must
    start a word, never read as FTS5's syntax. What items say of themselves (title, reference,
    repository, author, labels) is searched first and ranked by bm25, the title weighing most; only
    when that does not fill the list, their descriptions and comments too: a word in every comment
    costs nothing while titles hold it. Tests hold the plans: FTS5's match sorted by FTS5 itself
    (`ORDER BY rank LIMIT`, no temporary B-tree, snippets for the rows returned only), each row's
    item by its id, a reference's candidates walking `items_number` in order; and a search returns
    its limit however many items match. One search over 10 000 items with five comments each takes
    about 1-5 ms in a release build: an ignored test measures it on demand
    (`cargo test -p gargouille-store --release -- --ignored`), never in CI. It is a round's part (`RoundQuery::palette`): of one state of the store, never a
    source, so it may run at every key typed. `Engine::forge_search(connection, text)` asks the source
    (`Lookup::Search`, in its own syntax: GitHub's issue search, GitLab's instance search, Jira's JQL or `text ~`) when the user chooses it, refused without asking while
    it cannot be reached or a search's rate limit met has not reset yet (a search's limit is its own: it passes by searches only, never an item's read, and the connection's quota feeds report does not refuse a search).
    What it finds is stored in no feed, published, and opens like any stored item.
