# Releasing

Gargouille has one version, `[workspace.package].version` in `Cargo.toml`, which every crate
inherits; a release is the tag `v<version>` and its GitHub release. The version and
`CHANGELOG.md` come from the commits on `main`, through [git-cliff](https://git-cliff.org)
(`cliff.toml`) ([decision](decisions/0005-releases.md)).

## The release pull request

[`release-bot.yml`](../.github/workflows/release-bot.yml) runs on every push to `main`. When the
commits since the last tag call for a release, it opens or updates the pull request
`chore(release): v<next>` (branch `release-bot/next`), which:

- sets the version: `cargo xtask set-version <version> <date>` writes `[workspace.package]`,
  `Cargo.lock` and a `<release>` in the AppStream metainfo (`linux/`);
- regenerates `CHANGELOG.md`; its body is the new section.

It gets CI like any pull request. **Merging it releases:** the next run tags the commit that set
the version, `v<version>`, and creates a **draft** GitHub release with that section as its notes.
The tag starts [the release workflow](#the-release-workflow), which attaches the packages to the
draft and publishes it.

## What a commit does

The squash-merge title of a pull request is the commit, so it is what the changelog says:

| Commit type | Changelog section | Next version (before 1.0) |
|---|---|---|
| `feat` | Added | minor: 0.1.0 → 0.2.0 |
| `fix(deps)` (Renovate) | Dependencies | patch: 0.1.0 → 0.1.1 |
| `fix` | Fixed | patch |
| `perf` | Performance | patch |
| `revert` | Reverted | patch |
| `!` after the type, or a `BREAKING CHANGE:` footer | Breaking changes | minor |
| `docs`, `ci`, `test`, `build`, `refactor`, `style`, `chore` | none | none: no release on their own |

The first release is `0.1.0`. To change an entry, fix the title before merging; an edit to
`CHANGELOG.md` is lost the next time it is regenerated.

## The release app

The workflow acts as a GitHub App installed on this repository only (contents and pull requests,
read and write): what `GITHUB_TOKEN` creates triggers no workflow, so CI would never run on the
release pull request, and only the app may bypass the `release tags` ruleset that protects `v*`
tags. Its client id (variable `APP_CLIENT_ID`) and private key (secret `APP_PRIVATE_KEY`) are in
the GitHub Environment `release-bot`, which only `main` can deploy to. Each run mints a token
that expires within the hour.

## The release workflow

[`release.yml`](../.github/workflows/release.yml) runs on the `v*` tags (the release app creates
them, so they trigger workflows):

1. **`package`** (macOS 26, Apple silicon; Windows) builds the release packages
   with read-only tokens and no secret, caches off:

   | File | What it is | In `latest.json` |
   |---|---|---|
   | `Gargouille_<version>_aarch64.app.tar.gz` | the macOS app, as the updater downloads it | `macos-aarch64` |
   | `Gargouille_<version>_aarch64.dmg` | the macOS app, to install by hand | |
   | `gargouille_<version>_x64-setup.exe` | the Windows installer (NSIS, per user) | `windows-x86_64` |

   cargo-packager writes the macOS update tarball only while signing, so these jobs sign with the
   committed end-to-end test key, and delete those signatures. `cargo xtask release
   check-package` then installs the tarball's app and the installer (the job fails if there is
   none), and checks that the installed app prints the tag's version, reports an installation
   that updates itself (`MacApp`, `WindowsInstaller`), trusts the release key (its key id, pinned in the workflow as
   `RELEASE_KEY_ID`, which must also be the id of `crates/update/keys/release.pub`) and reads its
   updates from `<repository>/releases/latest/download/latest.json`, with the updater on.
   No Intel macOS build.
2. **`publish`** runs in the GitHub Environment `release` (deployable from `v*` tags only, after
   the maintainer's approval), with `contents: write`, `id-token: write` and `attestations: write`
   only:
   - it waits for the tag's draft release, and refuses a release that is already published;
   - it installs cargo-packager's CLI from the updater's revision, before the key is in the
     environment;
   - `xtask release sign`, the xtask binary built in the step before (never cargo: nothing is
     built while the key is in the environment), signs every file with the release key through
     the `cargo-packager` binary; it is the only step that sees the secrets
     `CARGO_PACKAGER_SIGN_PRIVATE_KEY` and `…_PASSWORD`. Each signature names the version and
     its signing time ([updates](updates.md#how-an-update-is-trusted)). An inline key is passed
     on without surrounding whitespace (a pasted secret often ends with a newline, which
     cargo-packager cannot decode); it is never printed;
   - `cargo xtask release verify` checks every file against `crates/update/keys/release.pub` and
     `RELEASE_KEY_ID`, and that its signature has a signing time and names the tag's version;
   - `cargo xtask release manifest` writes `latest.json` (the macOS and Windows update packages,
     their URLs in this release, their signatures, the release notes), refusing a repository
     that is not the one the app reads its updates from;
   - `actions/attest-build-provenance` attests every file, `latest.json` and the signatures
     included;
   - everything is attached to the draft, which is published as the latest release: that is what
     the app's endpoint serves.
3. **The RPM** is not this workflow's: once the release is published, Packit has COPR build it from
   the tag, for about two hours ([packaging](packaging.md#the-rpm-fedora)). When it does not start or
   fails, build the package `gargouille` by hand in the COPR project, with the tag as its
   *Committish* (its default is `main`).

Every command checks that the tag is `v` and the workspace's version.

### A dry run

Run the workflow by hand (Actions, *Release*, *Run workflow*, on any branch, or
`gh workflow run release.yml --ref <branch>`): the same builds and checks, then the files are
signed with the end-to-end test key, verified against it, given a `latest.json`, and kept as the
workflow artifact `release-dry-run`. It uses no environment and no secret, attests nothing, deploys nothing and
touches no release. On a fork, a `v*` tag builds and checks the packages and publishes nothing.

### Code signing and notarization

macOS notarization and Windows code signing need certificates the project does not have yet; the
workflow has neither. They belong to the `package` job's *Package* step, as cargo-packager
configuration (`[package.metadata.packager.macos] signing-identity`,
`[package.metadata.packager.windows]`'s certificate or sign command) and variables of that step:

- macOS: `APPLE_CERTIFICATE` (the Developer ID Application certificate, base64 `.p12`) and
  `APPLE_CERTIFICATE_PASSWORD`, imported by cargo-packager; for notarization, `APPLE_API_KEY`,
  `APPLE_API_ISSUER` and `APPLE_API_KEY_PATH` (an App Store Connect key), or `APPLE_ID`,
  `APPLE_PASSWORD` and `APPLE_TEAM_ID`;
- Windows: the certificate, or the credentials of the signing service the sign command calls.

The job then needs an environment holding those secrets. Code signing happens before the
packages are signed for the updater, so the minisign signatures cover the signed packages.

## Verifying a download

Every file of a release has a minisign signature (`<file>.sig`, base64-encoded as cargo-packager
writes it) by the release key, and a build provenance attestation.

```sh
# The release key (from the repository, or crates/update/keys/release.pub of a checkout).
curl -fsSLO https://raw.githubusercontent.com/gargouille-dev/gargouille/main/crates/update/keys/release.pub
base64 -d < release.pub > release.minisign.pub      # key id 55495E00C5E4DEA7
file=gargouille_0.2.0_x64-setup.exe
base64 -d < "$file.sig" > "$file.minisig"
minisign -V -p release.minisign.pub -m "$file" -x "$file.minisig"
# Signature and comment signature verified
# Trusted comment: timestamp:…	file:gargouille_0.2.0_x64-setup.exe	version:0.2.0

# Built by this repository's release workflow, from the tag:
gh attestation verify "$file" --repo gargouille-dev/gargouille \
  --signer-workflow gargouille-dev/gargouille/.github/workflows/release.yml --source-ref refs/tags/v0.2.0
```
