# Diagnostics

Gargouille logs to stderr and to `logs/gargouille.log` in the state directory
(`~/.local/state/gargouille/logs` on Linux, `state/logs` in the data directory on macOS and Windows). On Linux and macOS only
its owner reads the folder and the files. The file is set aside at 10 MiB (`gargouille.log.1`, the latest, to
`gargouille.log.3`); older ones are deleted.

The level is `info`. `RUST_LOG` raises or narrows it, as in any Rust program, and it is the only
setting read from the environment:

```sh
RUST_LOG=debug gargouille                              # everything at debug
RUST_LOG=info,gargouille_engine=debug gargouille       # the engine's sync and briefs only
RUST_LOG=info,gargouille_engine=debug,gargouille_source=debug gargouille # and each round's requests
RUST_LOG=info,gargouille_source::http=debug gargouille # each request to a forge
```

At `debug`, spans say how long their work took as they close (`time.busy`, `time.idle`):

| Span | Fields |
|---|---|
| `sync.feed` | `feed`, `connection`, `entries` listed, `unchanged`, items `changed` in the store, the quota `remaining`; then a `feed requests` line with its `requests` and `not_modified` (304s), when `gargouille_source=debug` shows them |
| `http.request` | `method`, `url` without its query, `status`, the quota `remaining`, or the `error` in a word (`unreachable`, `rate_limited`…) |
| `details.read` | `item`, `unchanged`, `sections` |
| `brief.call` | `item`, the round's `queued` and `writing`, its `failure` (`call`, `guard`) |
| `store.write` | `waited_us` for the writer, `changes` |
| `bridge.apply` | `revision`, `changes`, `inbox_rows`, `view_rows`, `items`; its time is the main thread's |

No token, header value, query or title is logged, nor what a comment says. The file does name
repositories and items: request paths (`/repos/acme/widget/pulls/3`), item keys
(`github:github.com/acme/widget!3`, some at `info` and `warn`) and connection names; a repository
owned by a person carries their login. Read it before sharing it. A `RUST_LOG` that does not read is said once, and `info` holds.
