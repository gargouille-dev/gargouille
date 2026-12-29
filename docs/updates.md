# Updates

Gargouille updates itself on macOS and Windows, with
[cargo-packager](https://github.com/crabnebula-dev/cargo-packager)'s updater
([decision](decisions/0004-updater.md)). On Fedora `dnf` updates the RPM: that build
leaves the updater out (feature `self-update` of `gargouille` and `gargouille-update`).

The packages are described in [packaging](packaging.md).

## Who updates what

`gargouille_platform::Install::detect()` decides:

| Installation | Detected by | Updated by |
|---|---|---|
| macOS app | the binary is in `<Name>.app/Contents/MacOS/` | the app, replacing the bundle |
| Windows installer | `uninstall.exe` next to the binary | the app, running the new installer |
| RPM | the binary is in `/usr/bin/` | `dnf`: `gargouille update` and "Check for updates" give the command |
| RPM, on a Fedora Atomic desktop | the same, and `/run/ostree-booted` exists | `rpm-ostree`, the same way |
| anything else (`cargo run`…) | | nobody |

## In the app

The version running is at the end of the status bar, on every platform. Its menu checks for updates,
opens the version's release notes and copies the version (`shell::version`). On the RPM, and on a
copy built from source, "Check for updates" checks nothing: it says who updates this copy, and how.

Where the app updates itself (`UpdateState`, shared by every window as `state::Updating`):

- it looks for a newer version as it starts, then every four hours, and **downloads it at once**;
  the signature is verified before anything is installed;
- on macOS it then replaces the bundle, what runs staying as it is; on Windows the app has to quit
  first, so its installer runs once it has (`AfterQuitting`, done by `main` when the event loop
  ends): with its progress shown and the app started again after "Restart to update", unseen and
  nothing started after a plain quit. When the session closes, nothing is installed, and the
  shutdown is not held up: the next start downloads it again;
- it **never restarts by itself**: the title bar shows the download, then "Restart to update"
  (`shell::update_notice`), which asks first while agents work. Its × hides it until the next
  version; the update applies all the same the next time the app starts;
- what it does by itself fails quietly (offline, say): the version's menu says when the last check
  was and what it found, so that a server that keeps serving an old version can be noticed. A check
  the user asks for tells what it found;
- "Update automatically", in the same menu, turns this off (`[updates] automatic` in
  [`settings.toml`](configuration/settings.md)): it then checks, and downloads, only when asked.

On macOS the app can only replace itself where its user may write: not on its disk image, nor in the
read-only copy macOS runs of an app just downloaded (App Translocation), nor where someone else
installed it. `gargouille_platform::bundle_replaceable` tells before anything is looked for: the app
then checks nothing, and "Check for updates" says why and what to do. cargo-packager would otherwise
ask for an administrator's password.

## How an update is trusted

- The app reads `latest.json` from its channel's endpoint, **over HTTPS only**. The updater
  refuses plain HTTP in builds without debug assertions; the method that would allow it is a
  disallowed method (`clippy.toml`), and a test pins the `Config` field to `false`.
- Each package must carry a **minisign signature** by the channel's key, and the signature must
  name the **version** the manifest advertises (anti-rollback: an old, validly signed package
  cannot be served as a new one).
- That check exists only on cargo-packager's main branch: the updater is pinned to one git
  revision (`Cargo.toml`), and the signing CLI must be installed from the same one.
- **Known gap:** nothing detects a frozen manifest, a server that keeps serving an old, validly
  signed release; the version's menu only says when the last check was and what it found.

## Channels and keys

| Channel | Endpoint | Key | Key id |
|---|---|---|---|
| Release | `https://github.com/gargouille-dev/gargouille/releases/latest/download/latest.json` | `crates/update/keys/release.pub` | `55495E00C5E4DEA7` |
| End-to-end test (feature `e2e-key`) | `http://127.0.0.1:38917/latest.json` | `crates/update/keys/e2e-test.pub` | `12719E2CC679EAA0` |

- The endpoint and the key are in the source, never read from the environment.
- `gargouille update --info` prints the key id, the endpoint, the detected installation,
  whether the updater is compiled in, and why the app can't replace itself, when it can't.
- **The test key cannot reach a release build:** `e2e-key` refuses to compile without debug
  assertions. Its private half (`keys/e2e-test.key`, no password) is committed on purpose.
- The release endpoint answers only once the repository is public.

### The release key

- Generated offline by the maintainer with `cargo packager signer generate` (password
  protected), backed up offline. Its public half is `crates/update/keys/release.pub`.
- The private key and its password are the secrets `CARGO_PACKAGER_SIGN_PRIVATE_KEY` and
  `CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD` of the GitHub Environment `release`, which only the
  release workflow uses, in the one step that signs ([releasing](releasing.md#the-release-workflow)).
  Pull requests never see them.
- **Losing it** means installed copies can no longer be updated.

### Rotating the release key

The app trusts the one key compiled into it, so a new key has to travel in an update signed
with the old one:

1. Generate key B offline, as above.
2. Release N: commit B's public key as `release.pub`, but sign N with the old key A (A's secrets
   still in the `release` environment). Installed copies accept N, and N trusts B.
3. Replace the secrets with B's. Release N+1 is signed with B.

Copies older than N must update through N; skipping it fails the signature check.

## From the command line

```sh
gargouille update --info   # key id, endpoint, installation, updater on/off, blocked
gargouille update          # checks for a newer version
gargouille update --yes    # checks and installs it, starting nothing (Windows: unseen)
```

On Windows a release build prints in a terminal only when piped, errors included
(`gargouille update 2>&1 | more`):
[no console window](packaging.md#no-console-window-on-windows).

## The end-to-end test

`cargo xtask update-e2e` (macOS and Windows) builds versions 0.0.1 and 0.0.2 from copies of the
tracked files, with the `e2e-key` feature, packaged and signed with the test key. It serves the
0.0.2 package and a `latest.json` on `127.0.0.1:38917`, installs 0.0.1 (the `.app` copied, the
NSIS installer run silently), then:

1. a manifest with another package's signature: `update --yes` must fail, 0.0.1 stays;
2. a manifest advertising 0.0.3 for the package signed as 0.0.2: it must fail, 0.0.1 stays;
3. the right manifest: `update --yes` succeeds, and the installed app reports 0.0.2;
4. 0.0.1 installed again and opened: it finds and downloads 0.0.2 by itself; its window closed, the
   installed app reports 0.0.2, and none runs.

