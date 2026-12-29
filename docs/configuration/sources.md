# `sources.toml`

The connections and their feeds, written by Settings › Connections (Add a feed offers the feeds a
connection can read). The running engine takes each change made there, and what was changed by hand
since with it: only the connections and feeds that differ stop, start or connect again. A file it
cannot read changes nothing until it is corrected; at launch, it keeps the engine from starting.

## Jira notifications (experimental)

```toml
[[feed]]
id = "bell"
connection = "jira"         # a Jira Cloud connection (*.atlassian.net) with an account
kind = "notifications"
```

The bell's notifications of a Jira Cloud site. Jira's REST API has none: they are read from
Atlassian's GraphQL gateway (`https://<site>/gateway/api/graphql`, `notifications.notificationFeed`),
with the connection's email and API token, routed to the site by its cloud id (read once per
connection from `https://<site>/_edge/tenant_info`). The query is in the gateway's public schema
but not in its documentation: the feed is **experimental**, and marked so in Add a feed and in the
feed's row ("Uses an undocumented Atlassian API; it may stop working."). It can stop working with
no notice; a JQL feed on the tickets that involve you is the fallback, without the mentions made
elsewhere.

The gateway's feed covers every site of the account: only the connection's site is kept, and only
tickets (a link to `/browse/<key>`). Each ticket is one entry, the same item other Jira feeds
bring. Freshness is the notifications': the feed keeps the newest notification it saw (its
cursor), and a ticket is read again only when a notification about it came since, or when it is
not stored; otherwise the stored copy stays. Tickets are read 8 at once and handed over as they
come. One that cannot be read shows what its notification said (or stays as stored) and is read
again next poll; the quota spent or the network gone stops the reads and fails the poll.

Why a ticket is there comes from its notifications' `category` and `content.type` (the types seen
on a real site: `mentioned`, `updated`, `created`, `reacted`; the `message` is in the user's
language and is never read). A mention needs you. An assignment arrives as a direct `updated`: it
is one when the ticket, read, is assigned to you and was not when last read (an `assigned` type is
taken too, should a site send it); it needs you, and stays so until the ticket is read again.
Anything else on a ticket of yours (a direct `created` linking to a comment, a reaction to your
comment, another change, the ticket created) can wait, and so can what you watch. A mention or an
assignment wins over newer notifications about the same ticket. Unread is the notifications'
`readState`. The cursor keeps the newest notification seen and which tickets were yours. It
reads the newest 100 notifications (5 pages of 20), at most every two minutes. It is an event feed: its tickets reach the inbox. A public connection
(`auth = "none"`) and Jira Server or Data Center do not offer it; Add a feed offers it under
"Notifications", and opens on "A list for views" since it is Jira's only (experimental) one.
