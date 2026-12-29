//! Repository tasks, run as `cargo xtask <command>`.
//!
//! Commands:
//! - `check-docs`: the crate table of `docs/architecture.md` lists exactly the workspace's packages.
//! - `check-deps`: no gpui crate twice in the graph (gpui-kit pins them together), and no gpui in
//!   the backend crates (they stay testable without a GPU).
//! - `check-ui`: sizes come from the design tokens, and the app reaches gpui-kit's components
//!   through `gargouille-ui` only (docs/design.md).
//! - `check-layers`: the app's modules, and a session's in the engine, import only from those below them
//!   (docs/architecture/app-crate.md).
//! - `visual [--container] [--shard k/n] [cargo test arguments]`: the golden-image test of the
//!   component stories, with the pinned Mesa (Linux); `--container` runs it in
//!   `ci/visual.Containerfile` (podman), `--shard` draws every n-th story from the k-th.
//! - `install [--uninstall]`: a native build on a developer's Linux desktop: the release binary in
//!   `~/.local/bin`, the desktop entry and the icon under the XDG data directory (docs/packaging.md).
//! - `package [--profile P] [--features F] [--formats F]`: the app's package for this OS (macOS,
//!   Windows).
//! - `smoke [cargo build arguments | --packaged [--profile P] [--features F]]`: the app prints its
//!   version and installation, starts and opens its window.
//! - `update-e2e`: an installed 0.0.1 updates itself to 0.0.2, and refuses bad packages (macOS,
//!   Windows).
//! - `bless [--container | --from-run <id>]`: rendered images become the goldens: drawn now in
//!   the container, from a CI run, or from the last local `visual`.
//! - `release <command>`: the release workflow's steps: install the signing CLI, check an
//!   installed package's version, key and endpoint, sign and verify a release's files, write the
//!   updater's `latest.json` (docs/releasing.md).
//! - `set-version <version> <date>`: the next release's version in the workspace, `Cargo.lock`
//!   and the metainfo's `<releases>` (docs/releasing.md).
//! - `record-agent --out <file> --scenario <name> [--folder <dir>] [--resume <id>] -- <agent
//!   command>`: a session with an agent (new, or resumed), driven from the terminal and recorded
//!   for the replay in tests (docs/testing/agent-recordings.md).

mod install;
mod layers;
mod package;
mod record_agent;
mod release;
mod smoke;
mod ui_check;
mod update_e2e;
mod version;
mod visual;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};
use cargo_metadata::MetadataCommand;

const ARCHITECTURE: &str = "docs/architecture.md";
const TABLE_START: &str = "<!-- crates:start -->";
const TABLE_END: &str = "<!-- crates:end -->";

const USAGE: &str = "usage: cargo xtask <command>

commands:
  check-docs
  check-deps
  check-ui
  check-layers
  visual [--container] [--shard k/n] [cargo test arguments] | visual --prune
  install [--uninstall]
  package [--profile P] [--features F] [--formats F]
  smoke [cargo build arguments | --packaged [--profile P] [--features F]]
  update-e2e
  bless [--container [story filters] | --from-run <CI run id>]
  release install-packager | check-package | sign | verify | manifest …
  set-version <version> <date>
  record-agent --out <file> --scenario <name> [--folder <dir>] [--resume <session id>] -- <agent command> [args]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["check-docs"] => check_docs(),
        ["check-deps"] => check_deps(),
        ["check-ui"] => workspace_root().and_then(|root| ui_check::check_ui(&root)),
        ["check-layers"] => workspace_root().and_then(|root| layers::check_layers(&root)),
        ["visual", "--prune"] => visual::prune_target_volumes(),
        ["visual", args @ ..] if args.contains(&"--container") => {
            let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--container").collect();
            visual::visual_in_container(&args)
        }
        ["visual", cargo_args @ ..] => visual::visual(cargo_args),
        ["install", args @ ..] => install::install(args),
        ["package", args @ ..] => package::Build::parse(args)
            .and_then(|build| package::package(&build))
            .map(drop),
        ["release", args @ ..] => release::release(args),
        ["smoke", args @ ..] => smoke::smoke(args),
        ["update-e2e"] => update_e2e::update_e2e(),
        ["bless"] => visual::bless(None),
        ["bless", "--container", filters @ ..] => visual::bless_in_container(filters),
        ["bless", "--from-run", run] => visual::bless(Some(run)),
        ["set-version", version, date] => version::set_version(version, date),
        ["record-agent", args @ ..] => record_agent::record_agent(args),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// The workspace's root directory.
fn workspace_root() -> Result<std::path::PathBuf> {
    let metadata = MetadataCommand::new().no_deps().exec().context("cargo metadata")?;
    Ok(metadata.workspace_root.into_std_path_buf())
}

/// Fails when `docs/architecture.md` and the workspace disagree on the list of crates.
fn check_docs() -> Result<()> {
    let metadata = MetadataCommand::new().no_deps().exec().context("cargo metadata")?;
    let workspace: BTreeSet<String> = metadata
        .workspace_packages()
        .iter()
        .map(|package| package.name.to_string())
        .collect();

    let path = metadata.workspace_root.join(ARCHITECTURE);
    let text = fs::read_to_string(&path).with_context(|| format!("reading {path}"))?;
    let documented = documented_crates(&text)?;

    let missing: Vec<_> = workspace.difference(&documented).collect();
    let stale: Vec<_> = documented.difference(&workspace).collect();
    if missing.is_empty() && stale.is_empty() {
        return Ok(());
    }
    bail!("{ARCHITECTURE} is out of date: not documented {missing:?}, documented but gone {stale:?}");
}

/// Fails when a gpui crate is in the dependency graph in more than one version.
fn check_deps() -> Result<()> {
    // Every feature: a gpui dependency behind an optional feature of a backend crate counts.
    let metadata = MetadataCommand::new()
        .features(cargo_metadata::CargoOpt::AllFeatures)
        .exec()
        .context("cargo metadata")?;
    let duplicates = duplicated_gpui_crates(
        metadata
            .packages
            .iter()
            .map(|package| (package.name.as_str(), package.version.to_string())),
    );
    if !duplicates.is_empty() {
        bail!("gpui crates in several versions (they must all come from gpui-kit's pins): {duplicates:?}");
    }
    let leaks = backend_crates_reaching_gpui(&metadata)?;
    if !leaks.is_empty() {
        bail!(
            "backend crates depend on gpui (only {UI_CRATES:?} may; the backend stays testable without a GPU): {leaks:?}"
        );
    }
    let crossed = crossed_sandbox_boundaries(&own_dependencies(&metadata));
    if !crossed.is_empty() {
        bail!(
            "{crossed:?}: the engine knows no sandbox provider, a provider knows no engine, and gargouille-sandbox \
             none of our crates (docs/architecture/sandbox.md)"
        );
    }
    let async_runtimes = desktop_runtime_dependencies(&metadata);
    if !async_runtimes.is_empty() {
        bail!(
            "the desktop crates depend on {async_runtimes:?} directly: they await the engine's handles on \
             gpui's executor, and only the engine runs a runtime (docs/architecture.md)"
        );
    }
    Ok(())
}

/// Which of our crates each of our crates depends on, but in its tests.
fn own_dependencies(metadata: &cargo_metadata::Metadata) -> Vec<(String, String)> {
    let packages = metadata.workspace_packages();
    let ours: BTreeSet<&str> = packages.iter().map(|package| package.name.as_str()).collect();
    packages
        .iter()
        .flat_map(|package| {
            package
                .dependencies
                .iter()
                .filter(|dependency| dependency.kind != cargo_metadata::DependencyKind::Development)
                .filter(|dependency| ours.contains(dependency.name.as_str()))
                .map(|dependency| (package.name.to_string(), dependency.name.clone()))
        })
        .collect()
}

/// What among `ours` ties the engine and a sandbox provider together, or the abstraction between
/// them to anything, through other crates of ours too: no other crate depends on ours.
fn crossed_sandbox_boundaries(ours: &[(String, String)]) -> Vec<String> {
    let provider = |name: &str| name.starts_with("gargouille-sandbox-");
    let crates: BTreeSet<&str> = ours.iter().map(|(from, _)| from.as_str()).collect();
    crates
        .into_iter()
        .flat_map(|from| {
            reached(ours, from)
                .into_iter()
                .filter(move |to| match from {
                    "gargouille-sandbox" => true,
                    "gargouille-engine" => provider(to),
                    from => provider(from) && *to == "gargouille-engine",
                })
                .map(move |to| format!("{from} → {to}"))
        })
        .collect()
}

/// Every crate `from` depends on in `ours`, itself or through others.
fn reached<'a>(ours: &'a [(String, String)], from: &'a str) -> BTreeSet<&'a str> {
    let mut reached = BTreeSet::new();
    let mut next = vec![from];
    while let Some(name) = next.pop() {
        let depended = ours.iter().filter(|(by, _)| by == name).map(|(_, on)| on.as_str());
        next.extend(depended.filter(|on| reached.insert(*on)));
    }
    reached
}

/// Async runtimes the desktop crates name as direct dependencies.
fn desktop_runtime_dependencies(metadata: &cargo_metadata::Metadata) -> Vec<String> {
    const RUNTIMES: &[&str] = &["tokio", "async-std", "smol"];
    metadata
        .workspace_packages()
        .into_iter()
        .filter(|package| ["gargouille", "gargouille-ui"].contains(&package.name.as_str()))
        .flat_map(|package| {
            package
                .dependencies
                .iter()
                .filter(|dependency| RUNTIMES.contains(&dependency.name.as_str()))
                .map(move |dependency| format!("{} → {}", package.name, dependency.name))
        })
        .collect()
}

/// The crates allowed to depend on gpui: the desktop app and what only it uses. Every other
/// workspace crate is backend, testable without a GPU.
const UI_CRATES: &[&str] = &["gargouille", "gargouille-ui", "gargouille-update", "xtask"];

/// The backend crates whose dependencies (normal ones, transitively) include a `gpui*` crate.
fn backend_crates_reaching_gpui(metadata: &cargo_metadata::Metadata) -> Result<Vec<String>> {
    use std::collections::{HashMap, HashSet};

    let resolve = metadata
        .resolve
        .as_ref()
        .context("cargo metadata has no dependency graph")?;
    let names: HashMap<_, _> = metadata
        .packages
        .iter()
        .map(|package| (&package.id, package.name.as_str()))
        .collect();
    let edges: HashMap<_, Vec<_>> = resolve
        .nodes
        .iter()
        .map(|node| {
            let normal = node
                .deps
                .iter()
                .filter(|dep| {
                    dep.dep_kinds
                        .iter()
                        .any(|kind| kind.kind == cargo_metadata::DependencyKind::Normal)
                })
                .map(|dep| &dep.pkg)
                .collect();
            (&node.id, normal)
        })
        .collect();
    let mut leaks = Vec::new();
    for package in metadata.workspace_packages() {
        if UI_CRATES.contains(&package.name.as_str()) {
            continue;
        }
        let mut seen = HashSet::new();
        let mut stack = vec![&package.id];
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            if names.get(id).is_some_and(|name| name.starts_with("gpui")) {
                leaks.push(package.name.to_string());
                break;
            }
            stack.extend(edges.get(id).into_iter().flatten());
        }
    }
    Ok(leaks)
}

/// The gpui crates (`gpui*`) present in more than one version, with their versions.
fn duplicated_gpui_crates<'a>(
    packages: impl IntoIterator<Item = (&'a str, String)>,
) -> BTreeMap<&'a str, BTreeSet<String>> {
    let mut versions: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (name, version) in packages {
        if name.starts_with("gpui") {
            versions.entry(name).or_default().insert(version);
        }
    }
    versions.retain(|_, versions| versions.len() > 1);
    versions
}

/// The crate names in the first column of the table between the markers, written as `name`.
fn documented_crates(text: &str) -> Result<BTreeSet<String>> {
    let (_, rest) = text
        .split_once(TABLE_START)
        .with_context(|| format!("{ARCHITECTURE} has no {TABLE_START} marker"))?;
    let (table, _) = rest
        .split_once(TABLE_END)
        .with_context(|| format!("{ARCHITECTURE} has no {TABLE_END} marker"))?;
    Ok(table
        .lines()
        .filter_map(|line| line.trim().strip_prefix("| `"))
        .filter_map(|cell| cell.split_once('`').map(|(name, _)| name.to_owned()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_first_column_between_the_markers() {
        let text = "| `outside` | no |\n<!-- crates:start -->\n| Crate | Role |\n|---|---|\n| `xtask` | tasks |\n\
                    | `gargouille-ui` | components |\n<!-- crates:end -->\n";
        let crates = documented_crates(text).unwrap();
        assert_eq!(crates, BTreeSet::from(["xtask".to_owned(), "gargouille-ui".to_owned()]));
    }

    #[test]
    fn the_engine_and_the_sandbox_providers_do_not_know_each_other() {
        let ours = |all: &[(&str, &str)]| -> Vec<(String, String)> {
            all.iter()
                .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
                .collect()
        };
        let fine = ours(&[
            ("gargouille-engine", "gargouille-sandbox"),
            ("gargouille-sandbox-host", "gargouille-sandbox"),
            ("gargouille-sandbox-host", "gargouille-platform"),
            ("gargouille", "gargouille-sandbox-host"),
        ]);
        assert_eq!(crossed_sandbox_boundaries(&fine), Vec::<String>::new());
        let crossed = ours(&[
            ("gargouille-engine", "gargouille-sandbox-host"),
            ("gargouille-sandbox-host", "gargouille-engine"),
            ("gargouille-sandbox", "gargouille-model"),
        ]);
        assert_eq!(crossed_sandbox_boundaries(&crossed).len(), 3);
        // Through another crate.
        let through = ours(&[
            ("gargouille-engine", "gargouille-agent"),
            ("gargouille-agent", "gargouille-sandbox-host"),
        ]);
        assert_eq!(
            crossed_sandbox_boundaries(&through),
            ["gargouille-engine → gargouille-sandbox-host"]
        );
    }

    #[test]
    fn a_gpui_crate_in_two_versions_is_reported() {
        let duplicates = duplicated_gpui_crates([
            ("gpui-pre", "0.3.15".to_owned()),
            ("gpui-pre", "0.3.12".to_owned()),
            ("gpui-kit", "0.12.0".to_owned()),
            ("serde", "1.0.0".to_owned()),
            ("serde", "0.9.0".to_owned()),
        ]);
        assert_eq!(duplicates.keys().copied().collect::<Vec<_>>(), ["gpui-pre"]);
    }

    #[test]
    fn a_missing_marker_is_an_error() {
        assert!(documented_crates("| `xtask` | tasks |").is_err());
    }
}
