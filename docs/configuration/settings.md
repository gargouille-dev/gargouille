# `settings.toml`

```toml
version = 1

[sessions]
root = "/home/me/work/sessions" # where new sessions' folders are made; absolute
clone_roots = ["/home/me/work", "/home/me/oss"] # where your git clones are looked for; absolute

[appearance]
theme = "dark"                  # "system" (the default), "light" or "dark"
density = "comfortable"         # "compact" (the default) or "comfortable"
text_size = 16                  # 12 to 18, in pixels (14, the default)
code_font = "Red Hat Mono"      # an installed font (the bundled JetBrains Mono, the default)
reduce_motion = true            # true or false (the system's, the default)

[discussion]
order = "oldest-first"          # "newest-first" (the default) or "oldest-first"

[updates]
automatic = false               # true (the default): the app looks for newer versions of itself
```

A new session (Agents › New session, `+`, or several items chosen together: the inbox's selection, a
view's) opens at once as a draft with the default agent: nothing runs and nothing is made until its
first message, and closing it before leaves nothing. Its first message starts it in a new empty
folder made for it under `root`, named for when it starts (`2026-12-12T10-31-04Z`, `-2` after it
when two start in the same second). Without `root`, that is the data directory's `sessions`
(`~/.local/share/gargouille/sessions` on Linux). Deleting the session removes its folder only while
it is still empty: what the agent wrote there stays. Should Gargouille stop between making the
folder and storing the session (a crash), that empty folder stays under the root, Gargouille's no
longer: nothing removes it. Settings › Agents shows the folder and changes it; writing the default
there removes the key.

Gargouille looks for your own git clones, for a new session to work in: a new session's
"Where it runs" under its composer lists them, after the scratch folder, and, once you type, the
repositories your connections list that are not cloned. One of those is cloned when the session's
first message is sent, under the first of the clone roots that exists, by its forge's host and its
path there (`~/src/github.com/acme/widget`), never inside another clone nor over a folder that is not
a clone of it; with none there, under the data directory's `clones`. It looks under `clone_roots`, three folders deep
at most (`~/src/github.com/acme/widget`), leaving out hidden folders, links and what is inside a
clone; without `clone_roots`, under your home directory's `github`, `gitlab`, `src`, `code`,
`projects`, `repos`, `git`, `dev` and `workspace`. Each clone is matched by its remotes to your
connections' repositories (`origin` first). The list is kept while Gargouille runs and looked for
again in the background every few minutes; Gargouille's own clones (under the data directory's
`clones`) are listed after yours. `clone_roots = []` turns it off: your clones are not looked for.
The paths are whole: `~` is not your home directory there.

`[appearance]` is how every window looks, changed by Settings › Appearance and applied at once to
every window. `theme = "system"` follows the desktop's light or dark while Gargouille runs;
`density` is how tightly the lists and controls are packed. `text_size` is the size of body text:
every text, space and control scales with it. `code_font` is the family diffs, terminals and code
blocks are drawn in: Settings › Appearance offers the installed monospace fonts; a font no longer
installed draws in JetBrains Mono, the file keeping its name. `reduce_motion` stops spinners and
panels from animating; without it, Gargouille follows the system's setting: on Linux as it
changes, on macOS and Windows each time a Gargouille window comes forward. A default is no key (motion following the system included). A Light or Dark theme is forced on the native
windows too (their title bar, on macOS); System leaves them to the desktop.

`[discussion] order` is the order every item's discussion reads in, chosen in Settings ›
Appearance: newest first, as a forge's timeline reads now, with the comment editor above the newest
comment; or oldest first, the editor under the newest. Either way, comments that come while an item
is read wait behind a "Show new comments" button where they will show (in the title newest first,
above the editor oldest first), so what is being read does not move. It is a key
of version 1: an older Gargouille logs it and leaves it in the file.

`[updates] automatic = false` keeps Gargouille from looking for newer versions of itself, chosen in the
version's menu, in the status bar: it then checks only when asked ([updates](../updates.md)). It has no
effect where the app does not update itself, as with the RPM. A key of version 1 too.

Without the file, the defaults hold. A file without a `version`, with one there is none of, of
another shape, with a `root` or a `clone_roots` path that is not absolute, a `theme`, `density`,
`text_size` or discussion `order` there is none of, an empty `code_font`, or written by a newer Gargouille (its `version` is read first) is not read: Gargouille goes
on with the defaults and never writes over it (Settings › Agents and Settings › Appearance say
so, and why: changes there hold until it quits). Gargouille changes the file in place: your
comments and the keys this version does not know (logged) stay.
