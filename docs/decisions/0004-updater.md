# 0004. cargo-packager's updater

Date: 2026-12-01. Status: accepted; for Linux, replaced by [0008](0008-rpm-for-fedora.md).

## Context

gpui-kit ships no updater: its [Auto Update](https://gpui-kit.com/docs/auto-update) page leaves the
policy to the app or the package manager. Linux ships as a Flatpak, which updates itself. macOS
and Windows need an updater, and an update must be verified beyond HTTPS.

## Options

| | Signed metadata | Installs | Notes |
|---|---|---|---|
| Zed's own updater | No (HTTPS and OS code signing) | dmg, Inno Setup, tar.gz | GPL: cannot be reused |
| `self_update` (the kit's example) | No (SHA-256 sums) | a single binary | No `.app` or installer |
| Velopack | No (checksums in an unsigned feed) | Setup.exe, .pkg, AppImage | Delta updates; packaging needs .NET |
| cargo-packager | Yes: minisign per package, and the signed version (main branch) | `.app.tar.gz`, NSIS, MSI, AppImage | One tool for packages and updates |

## Decision

cargo-packager's updater, pinned to one git revision for the version-in-signature check, with
the signing CLI from the same revision. Details: [updates](../updates.md).

## Consequences

- No delta updates.
- No AppImage: cargo-packager downloads the AppImage tools (`linuxdeploy` and its AppImage
  plugin, from a moving `continuous` release) without verifying them. Linux is Flatpak only.
- On Windows the app exits and the installer replaces the files; if file locks become a
  problem, the Restart Manager approach (as in Zed) gets written, from scratch.
- Moving to a released cargo-packager once it carries the version check.
