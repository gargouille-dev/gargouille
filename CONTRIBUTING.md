# Contributing

Start with [docs/architecture.md](docs/architecture.md) for the map and
[docs/guidelines.md](docs/guidelines.md) for the rules. Planned work lives in
[issues](https://github.com/gargouille-dev/gargouille/issues) and
[milestones](https://github.com/gargouille-dev/gargouille/milestones), not in `docs/`.

## Build

The toolchain is pinned in `rust-toolchain.toml`; with [rustup](https://rustup.rs) it is installed on
first use. [gpui-kit](https://gpui-kit.com/docs/installation) needs:

| OS | Install |
|---|---|
| Fedora | `sudo dnf install gcc clang fontconfig-devel wayland-devel libxkbcommon-x11-devel libxcb-devel openssl-devel libzstd-devel vulkan-loader` |
| Ubuntu | `sudo apt install gcc g++ clang libfontconfig-dev libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev libssl-dev libzstd-dev libvulkan1` |
| macOS 15+ | `xcode-select --install` |
| Windows 10+ | Visual Studio 2022 Build Tools ("Desktop development with C++"), CMake on `PATH`, the MSVC Rust toolchain |

Linux also needs a working Vulkan driver to draw.

Run the app with `cargo run -p gargouille`. Its package for your OS (macOS, Windows): `cargo xtask package`, see
[docs/packaging.md](docs/packaging.md).

The components can be reviewed in the gallery:

```sh
cargo run -p gargouille-ui --features stories --bin gallery            # light
cargo run -p gargouille-ui --features stories --bin gallery -- --dark  # dark
```

## Checks

Every commit passes:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo deny check
cargo xtask check-docs
cargo xtask check-deps
cargo xtask check-ui
cargo xtask check-layers
```

CI ([`ci.yml`](.github/workflows/ci.yml)) runs on every pull request, on Linux only, to keep it
short: clippy and the tests with every feature, the [visual tests](docs/testing/visual.md), the smoke
test, formatting, spelling ([typos](https://github.com/crate-ci/typos)), workflow analysis
([zizmor](https://docs.zizmor.sh)) and rustdoc with `-D warnings`. The rest runs on `main` every
night and on demand ([`nightly.yml`](.github/workflows/nightly.yml)): clippy and the tests on
Windows and macOS, the tests with the default features (the release channel), the packaged apps'
smoke and update tests, `cargo deny` and a link check ([lychee](https://lychee.cli.rs),
`lychee.toml`). A failed night opens an issue labelled `nightly-failure`.

CI builds with the `ci` profile (`Cargo.toml`): no debug info and no optimisation, which keeps cold
builds and caches small; `Swatinem/rust-cache` (through the toolchain action) restores `target/`
between runs.

Locally, the `dev` profile keeps only file and line numbers for the workspace's crates (a debugger
can set breakpoints and step through lines, not inspect variables) and no debug info for
dependencies. Full debug info, without editing `Cargo.toml`:

```sh
cargo build --config profile.dev.debug=true --config 'profile.dev.package."*".debug=true'  # everything
cargo build --config 'profile.dev.package.<name>.debug=true'                                # one dependency
```

Pull requests also get a dependency review (a new dependency with a known vulnerability fails
it). [CodeQL](.github/workflows/codeql.yml) scans the Rust code and the workflows, and
[OpenSSF Scorecard](.github/workflows/scorecard.yml) the repository's supply-chain practices,
on every change to `main` and weekly; both report in Security → Code scanning.

Actions are official or widely maintained, and pinned by commit SHA with the version as a comment.
Renovate bumps both.

A change to a component's look updates its golden images: see [docs/testing/visual.md](docs/testing/visual.md).

## Rules for a change

- **Docs describe what exists.** A change to a crate or a rule updates `docs/` in the same pull
  request; something not built yet is an issue, not a page.
- **A decision gets a record** in [docs/decisions](docs/decisions/) when it takes effect.
- **Research** (what was found outside the code: a protocol, other projects, a spike) goes in
  [docs/research](docs/research/), one dated note per question, each finding saying how it was
  checked.
- **A new dependency** follows [docs/dependencies.md](docs/dependencies.md).
- **Commits** follow [Conventional Commits](https://www.conventionalcommits.org). The squash-merge
  title is the changelog entry and decides the next version ([releasing](docs/releasing.md)).
- **Nothing private** enters the repository: fixtures use `acme/…`, `example.com`, `KEY-1`.

## Toolchain bumps

Renovate opens the pull request for `rust-toolchain.toml`. In the same pull request, set
`rust-version` in `Cargo.toml` to the new minor version and fix the new lints.
