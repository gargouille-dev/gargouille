# `notifications.toml`

```toml
version = 1
on_close = "ask"            # closing the main window: "ask" (the first close asks), "keep-running", "quit"
tray = true                 # the icon in the system tray, while Gargouille runs
open_at_login = false       # start Gargouille when you log in
start_in_background = true  # started at login, open no window: the tray icon and notifications only
```

Closing the window with `keep-running`, Gargouille goes on in the background: it keeps syncing,
the agents keep working, and what needs the user arrives as a system notification, whose click
opens the window on it. Quitting is explicit (the menu, the shortcut), and asks first while agents
work. The first close asks which, with "Don't ask again" ticked: the answer is written here. Started
again while it runs, Gargouille brings the window of the one running forward.

The tray icon has a dot while something needs the user. Its native menu says how many things need
the user and how many agents work; lists what needs the user, each item with Open, Mark done,
Move to Later and Open in the browser; the agents working; pausing notifications for an hour or
eight (what the agents ask still shows); Sync now, Open and Quit. When Gargouille could not start,
the menu says so and offers Open (the window says why) and Quit. On Linux it is a
StatusNotifierItem: KDE shows it, GNOME with the AppIndicator extension only. Where the desktop shows none, the first close says so.

While Gargouille runs in the background (closing keeps it running, or it starts at login), it asks
the desktop to let it: on Linux through the Background portal, so GNOME lists it under "Background
apps"; a refusal is kept, to show. Starting at login is
opt-in: an XDG autostart entry
(`~/.config/autostart/dev.gargouille.Gargouille.desktop`) on Linux, a launch agent
(`~/Library/LaunchAgents/dev.gargouille.Gargouille.plist`) on macOS, the user's `Run` key on
Windows. Each starts `gargouille --login`, which opens no window when `start_in_background` is on.

Without the file, closing asks. A file without a `version`, with one there is none of, of another
shape, or written by a newer Gargouille (its `version` is read first) is not read: Gargouille goes
on with the defaults and never writes over it (Settings › Notifications says so: changes there hold until it quits). Gargouille changes the file in place: your comments
and the keys this version does not know (logged) stay. A change that cannot be written holds for
the run, and is written with the next one.
