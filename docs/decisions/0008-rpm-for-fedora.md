# 0008. An RPM for Fedora, in place of the Flatpak

Date: 2026-12-24. Status: accepted. Replaces the Linux part of [0004](0004-updater.md).

## Context

Gargouille runs the user's own tools: `git`, coding agents, and the shell and `node` they need, found
on the login shell's `PATH`. A Flatpak's sandbox stands in the way of all of it: the app could not run
agents, nor read files dropped on it. Opening the sandbox enough leaves little of its benefit
([#1035](https://github.com/gargouille-dev/gargouille/issues/1035)).

## Options

| | Runs the user's tools | Updates | Notes |
|---|---|---|---|
| Flatpak | Only with the sandbox opened to the host | Flatpak | What we had |
| AppImage | Yes | the app | cargo-packager downloads its tools without verifying them |
| RPM, our own repository | Yes | `dnf` | A signing key and hosting to look after |
| RPM on COPR | Yes | `dnf` | Fedora's service builds, signs and hosts |

COPR can be told to build by Packit, or by the release workflow with a COPR token. A token gives
access to every project of its account, and expires.

## Decision

An RPM for Fedora, built and hosted by COPR, which Packit asks for each published release. Users add
`https://gargouille.dev/gargouille.repo`, the only address published. Details:
[packaging](../packaging.md#the-rpm-fedora).

## Consequences

- Linux means Fedora, x86_64. Elsewhere, the app is built from source.
- COPR holds the signing key. Whoever can write to this repository can have an RPM published, without
  the approval of the `release` environment: to look at again when more people can.
- Fedora's Rust builds it: `rust-version` waits for the Fedora versions we build for.
- The app is not sandboxed.
- Moving the COPR project changes its key, which users then have to accept.
