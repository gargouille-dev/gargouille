# Packaging

| OS | Package | Built by | Updated by |
|---|---|---|---|
| macOS (15+) | `Gargouille.app` (and a `.dmg` in releases) | cargo-packager, formats `app` and `dmg` | the app ([updates](updates.md)) |
| Windows | NSIS installer, per user (no administrator rights) | cargo-packager, format `nsis` | the app |
| Fedora 44, 45 (x86_64) | RPM `gargouille`, without the updater | [COPR](#the-rpm-fedora) | `dnf` |

```sh
cargo xtask package                       # dev profile
cargo xtask package --profile release     # what a release ships
cargo xtask package --profile ci          # what CI builds
cargo xtask package --profile release --formats app,dmg   # macOS, with the disk image
```

`cargo xtask package` builds the `gargouille` binary with the given profile and features, then
runs `cargo packager` on it (formats `app` on macOS and `nsis` on Windows, unless `--formats`); the package lands in `target/packages/<profile directory>/`. The
configuration is `[package.metadata.packager]` in `crates/gargouille/Cargo.toml`.

## The RPM (Fedora)

Linux ships as an RPM for Fedora ([decision](decisions/0008-rpm-for-fedora.md)), built, signed and
served by [COPR](https://copr.fedorainfracloud.org), Fedora's build service:

```sh
sudo dnf config-manager addrepo --from-repofile=https://gargouille.dev/gargouille.repo
sudo dnf install gargouille
```

`gargouille.dev` serves that file from
[`gargouille-dev/website`](https://github.com/gargouille-dev/website); it points at COPR. The
package installs the same file, `rpm/gargouille.repo`, over the one the user added, so that an
update can move them to another repository. The two copies must stay identical, or `dnf` leaves the
package's aside (`.rpmnew`) and the nightly fails: change both together.

- `.copr/Makefile` is COPR's "make srpm", which has the network. It runs `.copr/srpm.sh`, which
  makes the source package: the sources of the commit, every crate of `Cargo.lock`
  (`cargo vendor`), and `rpm/gargouille.spec` with its version and release filled in. A commit
  with its version's tag is release `1`; any other is a snapshot, `0.<commit's date>.git<hash>`,
  which the release replaces.
- `rpm/gargouille.spec` builds it **without the network**, with `--no-default-features` (no
  updater: `dnf` updates it). It installs the binary, the icon, and the desktop entry and AppStream
  metadata of `linux/`.

[Packit](https://packit.dev) has COPR build each published release (`.packit.yaml`, which has
`srpm.sh` prepare the source package) into
[`axel7083/gargouille`](https://copr.fedorainfracloud.org/coprs/axel7083/gargouille/), the project
users install from. That project gives Packit the `builder` role and lists this repository in its
*Packit allowed forge projects*; this repository holds no COPR token. Packit trusts whoever can
write to this repository, without the approval of the `release` environment.

**The compiler is Fedora's Rust**, not the toolchain of `rust-toolchain.toml`. Before raising
`rust-version` in `Cargo.toml`, check that every Fedora version we build for ships it.

Each Fedora version needs its own build: a package built on one may not install on an older one.

To try it without COPR, in a container of the Fedora version wanted, brought up to date first
(`dnf upgrade`):

```sh
make -f .copr/Makefile srpm outdir=/tmp/rpm            # needs the network
dnf builddep /tmp/rpm/gargouille-*.src.rpm
rpmbuild --rebuild /tmp/rpm/gargouille-*.src.rpm       # does not
```

Every night, `nightly.yml` builds it this way on each Fedora version, without publishing it, then
installs it on a clean one: `rpm/check.sh` adds the repository as a user does, installs the
package, and starts the app.

## A native install (developers)

For a developer's own desktop, `cargo xtask install` installs a native
build like any other app (Linux only, elsewhere it says so):

```sh
cargo xtask install              # release build, then install
cargo xtask install --uninstall  # remove what it installed
```

It copies `target/release/gargouille` to `~/.local/bin/gargouille`, the desktop entry
(`linux/dev.gargouille.Gargouille.desktop`, with `Exec=` set to that binary's absolute path) to
`$XDG_DATA_HOME/applications/` and the icon to `$XDG_DATA_HOME/icons/hicolor/512x512/apps/`
(`XDG_DATA_HOME` defaults to `~/.local/share`), then refreshes the desktop and icon caches with
`update-desktop-database` and `gtk-update-icon-cache` when they exist, and lists what it
installed. The app uses the same data directory and keyring as `cargo run`. There is no updater:
run it again after pulling. `~/.local/bin` must be on `PATH` to start it from a terminal.

## The cargo-packager CLI

It must come from the same git revision as the updater library (`cargo-packager-updater` in
`Cargo.toml`): the updater only accepts signatures that name the package's version, which only
that revision's CLI writes. `cargo xtask package` reads the revision from `Cargo.lock` and runs
`cargo install cargo-packager --git … --rev <revision> --locked` when that one is not installed.

With `CARGO_PACKAGER_SIGN_PRIVATE_KEY` (and `…_PASSWORD`) set, cargo-packager signs each
package; the release key's secrets are in the GitHub Environment `release`
([updates](updates.md#the-release-key)). A release signs its files afterwards, with
`cargo packager signer sign` ([releasing](releasing.md#the-release-workflow)).

## No AppImage

cargo-packager downloads the tools that build an AppImage (`linuxdeploy`, `AppRun`,
`linuxdeploy-plugin-appimage` from a moving `continuous` release) without checking their hash.
Linux ships as an RPM ([decision](decisions/0008-rpm-for-fedora.md)). The NSIS tools it
downloads on Windows are pinned and checked by hash.

## The icon

`assets/icon/dev.gargouille.Gargouille.png` (512×512), the MVP's icon. The RPM installs it;
the macOS package still uses the platform's default.

**Windows.** `dev.gargouille.Gargouille.ico`, beside it, is the same image at 16, 20, 24, 32, 40,
48, 64 and 256 pixels; make it again when the PNG changes. The build script of the `gargouille`
crate compiles it into `gargouille.exe` as resource 1 (`windows/gargouille.rc`, with
`embed-resource`, which needs the Windows SDK's resource compiler, as gpui's build does). The
window, the taskbar, Explorer and the installer's shortcuts all take it from the executable; the
installer itself has it as `installer-icon`.

## No console window on Windows

A release build of `gargouille.exe` is a graphical program (`windows_subsystem = "windows"`):
starting it opens no console window. Builds with debug assertions (`cargo run`, the `ci` profile)
keep the console, where the log is read. The cost, without `unsafe` to attach to the terminal it
was started from ([decision](decisions/0001-no-unsafe.md)): in a terminal, a release build prints
(`--version`, `gargouille update`, the log) only when its output is redirected or piped, and the
shell does not wait for it. Errors and the log are on stderr, so redirect both:
`gargouille update 2>&1 | more` (the pipe hides the exit code). The log file is always written
([diagnostics](configuration/diagnostics.md)).

The programs the app starts (`git`, `gh`, `glab`, the agents) are console programs: started by a
program without a console, each would get a console window of its own. They are started with
`CREATE_NO_WINDOW` (`gargouille-agent`'s `Process::spawn`, `gargouille-engine`'s `Git::command`
and `LoginCli::spawn`); a new place that starts a program must do the same.

No automated test runs this build: the Windows jobs use the `ci` profile, which keeps the
console. After a change here, install a release package and check by hand that no console window
shows when the app starts, syncs and runs an agent.

The uninstaller keeps NSIS's default icon: cargo-packager's template has no setting for it.
