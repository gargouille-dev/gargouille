# Items, images and people shown in text

Read this to work on live item chips and references in text, Markdown images, or `@` mentions. Views see them through the [bridge](bridge.md).

- **Items shown in text are live** (`state::LiveItems`, behind `gargouille-ui`'s `live::Directory`
  and `live::References`, set when the engine starts and taken away with it): the bridge makes
  one `Entity<ItemSnapshot>` per item of the inbox's rows and replaces a changed one's snapshot
  in the update the rows change in, so a pull request merged changes in its inbox row, a chip in
  a conversation and an `@` suggestion in the same frame. Components look entities up while they
  draw and never make one: an item the inbox does not hold stays text (a link to it, a
  link), and shows once the bridge learns it. Opening one opens its tab; its menu is every
  item's (`item_menu`: Open, Open in the browser, Copy link, linking it to the session, the inbox's
  moves and Mark done or not, through the engine); an `@` suggests the items whose reference or title holds what is typed, as the
  inbox groups them, 20 at most. References are found on one context (`Engine::reference_context`:
  the connections' hosts, the containers of the items known) read on the engine's threads, again
  only in a batch that touched items, feeds or connections; a GitHub `#12` is the candidate
  Gargouille knows. Every reference the app writes (an inbox row, a tab, a chip, an `@`
  suggestion put in the composer, a linked item, a session's title) is written by its source
  (`Engine::reference`), never in a notation of the app's own, so it reads back as the same
  item. The resolver's revision changes when the context or the items known change (every
  window is drawn again, so texts are marked again), and comes from one counter, so an engine
  started again (a connection added) never repeats one.

- **A link in a text keeps what it points at** (#1085). The chip made from one asks
  `ReferenceResolver::link` while it draws, with the link as written: the `ItemLink` its source
  reads there and the app's words for its target, shown after the reference ("(comment)").
  `ItemDirectory::open` and `menu` are given that link with the key; none for an item named by a
  reference. `Markdown` carries what was written to the chip in the title of the link it makes,
  escaped, never in its text, which Markdown reads again; that link's scheme is drawn at random
  at each run, so no text's author can write one, with a title of theirs a copy would hold
  unseen. The composer's tokens hold it as their text. Two links to one item are two chips, each
  with its own.
  The app reads the link alone (`Engine::link`, neither the store nor the network: it is asked at
  each draw) and words every `LinkTarget`: "(comment)", "(code comment)", "(review)", "(files)",
  "(file)", "(commit 809ed39)", "(commits)". The menu of a chip made from a link copies that link
  as written and opens it in the browser, even when the item's page is not known; without a link,
  both are about the item's page. Only a web page is offered (`common::links`).

- **A link to a comment or a review opens its item at it** (#1090). Whoever asks the shell for an
  item gives a `shell::Destination`: the item, and the link followed when there is one, target
  and all. A click, Enter, the menu's Open and a link pasted in the palette all do, and
  `Shell::show_item`, `open_item` and `open_item_tab` decide where the item shows as they do
  without a link; the panel shown there is then told what to point at (`ItemPanel::point_at`).
  What is pointed at is that panel's own state (`item::pointed`), never stored:
  - the comment, found by its `Comment::id`, comes to the margin's top on a tint, by the panel's
    `RegionScroll` (each panel keeps its own place in the margin), at once or when the item's
    details come; the same link again does it again, and the item asked for alone points at
    nothing and moves nothing;
  - it is open and whole, its images with it, while the others stay cut, one pointed at before
    included (`sections::COMMENT_LINES`: the whole discussion is laid out at once, and
    untrusted). The
    folds kept are the user's choice, so following a link writes none; the user folding it does,
    and it then folds;
  - one said since the discussion was read (held back otherwise) shows, with those that came
    with it;
  - one the item does not have is looked for by reading the item again; only then is it said not
    to be there, or that it could not be looked for, with the link to open in the browser. Found
    in the item as its source has it, it is the user's: nothing is said nor read when it goes.
    A review that says nothing but its verdict has no entry in the conversation (its event and the
    Reviews section say it), which the words allow for.

- **A link to a file, a commit or a comment on the code opens the review there** (#1091): the
  same `Destination`, asked the same ways; `Shell::open_review` opens the review's tab, or brings
  it forward, and tells its page what to point at (`ReviewPage::point_at`, the page's own state in
  `review::pointed`, never stored). Only a change has a review: for anything else, the item opens.
  - A file, over all the commits: found by comparing each file's `Engine::file_anchor` with the
    link's, opened as from the files at the left (unfolded though viewed, its header on top).
  - A commit: the review of that commit alone, once the commits read have exactly one whose id
    starts as the link's. The files: all the commits. The commits have no page in the app: the
    review opens as it is, its picker lists them.
  - A comment, over all the commits: its thread is open whatever the "⋯" menu and the user's folds
    say, writing neither, until the user folds it or chooses in the menu; the comment is on its
    `Highlight`, brought into view by the kit (`ReviewDiffState::scroll_to_thread`). A thread
    whose line is gone, or not among those its patch shows, is on its file
    (`ReviewFiles::thread_lines`: the page draws it there too).
  - What the review as shown does not have is looked for by reading it again, whole; only then is
    it said not to be there, over the changes, with the link to open in the browser
    (`pointed::not_here`, the item panel's note too). A review that could not be read says that
    instead, and still leads there once read again: a commit out of reach is read again itself,
    only one its source no longer has (`ChangesRead::Failed`, `gone`) is looked for in the whole
    change.
  - Found once, it is the user's: nothing moves again by itself, and the review asked for alone, or
    other commits chosen, points at nothing. The review takes the keys, unless the user went
    elsewhere while it was read.

- **A link that may be to a comment on the code** (GitLab's `#note_…` on a merge request, as its
  kind says: `SourceKind::may_be_on_code`, the app knows no kind by name) is looked for in the
  conversation first, which costs no review read. When it is there on the code (GitLab keeps those
  in both, `Comment::on_code`), or is not there, the panel gives it to the shell
  (`item::OnTheCode`), which opens the review at it. Only while the panel is on screen, or as it
  comes back there: no tab opens over what the user went to. When the conversation or the review,
  read already, says it is on the code, the review opens at once. Its words stay "(comment)".

- **A bare reference (`#12`, `!45`) is never guessed** (#1012). It is read in the text's home, a
  repository (`Container`): the item's for an item's texts; for a session, the only repository it
  was started with (`session::home`: its item's, those of the items linked from the start, the one
  it works in; a ticket is in none; a sub-agent's is its parent session's), read with its
  transcript (`SessionWindow::home`). With none or several there is no home: bare references stay
  text, and the agent's instructions ask for the full form (`owner/repo#12`). Items linked later
  never change it. A session not started yet reads what is typed in its composer the same way
  (`Engine::home_of`, from where it will run).

- **Images in text are read by the engine, decoded by the app** (#908, #942).
  `Engine::image(url, home, asked)` reads an image a Markdown names in the background. One
  policy decides what is read unasked (`images::reads_unasked`): a forge attachment (GitHub's
  `user-attachments`, a GitLab upload) is, through the connection whose attachment it is,
  with its token on its own host only (each source kind knows its attachments' URLs,
  normalised, `Connector::attachment`; the engine knows no forge URL); any other only once
  the user activates it (`ImageOutcome::AskFirst` until then: agents' and people's text never
  makes the app send a request where its author chooses), through the one shared client
  without credentials (`Http::anywhere`: public addresses only, names resolved too, redirects
  included). HTTPS, 10 MB, PNG/JPEG/GIF/WebP by their bytes, never SVG; kept in memory and in
  the cache directory (`images`), bounded, an attachment under its connection (gone with it at
  the next start), another image for a day; a failure not asked again for five minutes, its
  kind (`ImageProblem`: too large, not drawn, unavailable) kept for the user. The app's loader
  (`images`) works in two steps: the size from the header, which lays the text out; then the
  pixels, only when the kit draws the image on screen or a screen away (`ImageLoader::pixels`),
  decoded off the UI thread, one at a time, at the size drawn (its own halved while that
  covers it), and again when drawn larger. Those kept are bounded: the least recently drawn let
  go and come back when drawn, those on screen stay; room is never why an image fails.

- **An image opens over the window** (`images::preview`, #1000), in the kit's `ImagePreview`,
  never in the browser unless asked there. Those shown together step together, a `Gallery`: an
  item's description's then its comments' (in the order the page has them, those waiting to be
  drawn left out), a message's (its text's, then those it sent), what a composer has attached.
  Which images a text shows is the kit's to say, read as it draws it (`Markdown::images_in`);
  the one activated says its place among them (`ImageLoader::open`), so the same image twice is
  two. The preview draws from the same slots, each image kept by its `Origin` (on the web, held,
  a file), so nothing is read or decoded twice, and one on another host is still read only when
  the user asks for that one, with the preview's button: stepping to it, or its thumbnail, asks
  nothing. Copy and Save as… take the bytes as they were served, from the engine.
- The images an agent says it read or edited (a finished `read` or `edit` tool call's locations)
  show from the same slots, a count beside the steps' summary and a thumbnail at the end of each
  step's line, and open together in the preview: each
  as its file is now, read again when a later call names it, not shown once it is gone. What a
  command wrote is not looked for: no tool call names it.
- **An agent's text shows files** (`![alt](file:///…)`): a message, a plan or a thought, never the
  user's own message nor what a forge says, whose `file:` images stay their alt text (the kit's
  `ImagesFrom`, said by the loader). Its instructions (`agents::instructions`) give it the
  syntax. The file is read unasked, from the session's folder, its additional directories and the
  temporary folder only, links followed first (`Origin::Shown`); another host's
  (`file://host/…`) never. No copy is kept, and each entry reads
  its files for itself: a file written again shows as it is now in the next message that shows it,
  and in an earlier one once the preview opens on it. Gone, it says it couldn't load.

- **People to mention** (what follows an `@` in a comment): `Engine::people(item, text)` asks
  `Connector::people` through the first connection of the item's kind and host that may be
  asked, never stored. Asked as the user types: one at a time per connection, never taking an
  item read's slot; a call whose handle is dropped (a text typed past) stops, never asked if it
  was still waiting its turn. A rate limit met passes the connection's people searches by
  (`Asking::People`, apart from a search's: GitHub answers it through GraphQL). GitHub asks one
  GraphQL request, the repository's `mentionableUsers` then a `type:user` search (an error on
  the repository alone keeps the users); GitLab the project's `members/all` and `/users?search=`
  together (the members alone when the instance keeps its users to admins), bots left out; Jira
  who can be assigned the ticket and `/user/search` together (`query` on Cloud, `username` on
  Server). Each person once, the item's own people first, with the text that mentions them in a
  comment (`Person::mention`: `@login`, Jira's `[~accountid:…]` turned into a mention node in
  Cloud's document, `[~name]` on Server). The item panel's comment editor asks it once the user
  pauses after an `@` (250 ms), a searching row under the people already seen, who are mentioned
  as their kind says (`SourceKind::person`, `Engine::known_person`: `@login` on GitHub and
  GitLab; none on Jira, whose discussions name people by display name).
