//! `check-layers`: the app's modules depend on each other in one direction only
//! (docs/architecture/app-crate.md).
//!
//! [`LAYERS`] lists every module of `crates/gargouille/src`, top to bottom: one imports only from
//! those after it, so no two depend on each other, even through others. The compiler accepts such
//! cycles inside a crate; they keep a module from being understood, tested or moved alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use regex::Regex;

use crate::ui_check::{code_of, rust_files};

/// The app's sources.
const APP: &str = "crates/gargouille/src";

/// The crate root, `lib.rs`: what no module declares nor the root re-exports from one is its own.
const ROOT: &str = "lib";

/// Some of the app's modules, at one height.
struct Layer {
    name: &'static str,
    /// Top to bottom: one may import those after it, unless they are `apart`.
    modules: &'static [&'static str],
    /// None imports another: what two of them need is in a layer below.
    apart: bool,
}

/// The app's modules by layer, top to bottom. A module imports only from those after it, in its
/// layer or the ones below.
const LAYERS: &[Layer] = &[
    // What runs: starting, the windows, the background.
    Layer {
        name: "app",
        modules: &[
            ROOT,
            "keymap",
            "background",
            "workspace",
            "live",
            "tray",
            "diagnostics",
            "update",
            "source_kinds",
        ],
        apart: false,
    },
    // The window's frame and what is around its pages.
    Layer {
        name: "shell",
        modules: &["shell", "status"],
        apart: false,
    },
    // What a tab or a list shows. The shell puts them together: a page knows no other.
    Layer {
        name: "pages",
        modules: &["settings", "views", "sessions", "review", "inbox"],
        apart: true,
    },
    // What the pages are made of.
    Layer {
        name: "parts",
        modules: &["item", "item_list", "item_menu", "images", "tell", "pointed"],
        apart: false,
    },
    // The bridge to the engine and the models the pages draw.
    Layer {
        name: "state",
        modules: &["state"],
        apart: false,
    },
    // The app's files.
    Layer {
        name: "config",
        modules: &[
            "setup",
            "shared_notifications",
            "shared_settings",
            "app_settings",
            "notifications",
            "ui_state",
            "open_tabs",
            "toml_file",
        ],
        apart: false,
    },
    // What knows none of the above.
    Layer {
        name: "common",
        modules: &["common"],
        apart: false,
    },
];

/// The imports that break the order, until they go
/// ([#1048](https://github.com/gargouille-dev/gargouille/issues/1048)): the module importing, the one it
/// imports. An entry no longer needed is an error: remove it. Never add one: move what is shared
/// to a layer both reach.
const NOT_YET_CUT: &[(&str, &str)] = &[];

/// A name taken from the crate's root: `crate::name…`, one of `crate::{name, …}`, or either through
/// as many `super` as it takes to climb there.
#[derive(Debug, PartialEq, Eq)]
struct Import {
    line: usize,
    name: String,
}

/// How many modules hold what the file at `path` (in the crate's sources) declares: none for the
/// root, one for `state.rs` and `state/mod.rs`, two for `state/groups.rs`.
fn depth(path: &str) -> usize {
    let inside = path.strip_prefix(APP).unwrap_or(path).trim_start_matches('/');
    match inside.strip_suffix("mod.rs") {
        Some(folder) => folder.matches('/').count(),
        None if inside == format!("{ROOT}.rs") => 0,
        None => inside.matches('/').count() + 1,
    }
}

/// How many modules written inside the file (`mod tests {`) hold what is at `at` in `code`: one
/// ends at the first closing brace as indented as it, as rustfmt writes it.
fn written_inside(code: &str, at: usize) -> usize {
    let opening = Regex::new(r"(?m)^([ \t]*)(?:pub(?:\([^)]*\))? )?mod \w+ \{$").expect("the pattern is valid");
    opening
        .captures_iter(&code[..at])
        .filter(|found| {
            let closing = format!("\n{}}}\n", &found[1]);
            !code[found.get(0).expect("the whole match").end()..at].contains(&closing)
        })
        .count()
}

/// The first name of every path of `text` that starts at the crate's root, tests' included: they
/// move with their module. `depth` modules hold the file's own code ([`depth`]).
fn imports(text: &str, depth: usize) -> Vec<Import> {
    let code = code_lines(text);
    let path = Regex::new(r"\b(crate|super)::").expect("the pattern is valid");
    let mut imports = Vec::new();
    // Where the last path read ends: a `super` inside it is part of it.
    let mut read = 0;
    for found in path.captures_iter(&code) {
        let start = found.get(1).expect("the group is not optional");
        if start.start() < read {
            continue;
        }
        let left = if start.as_str() == "crate" {
            0
        } else {
            (depth + written_inside(&code, start.start())).saturating_sub(1)
        };
        let after = found.get(0).expect("the whole match").end();
        let mut names = Vec::new();
        read = names_at_the_root(&code, after, left, &mut names);
        imports.extend(names.into_iter().map(|(at, name)| Import {
            line: code[..at].matches('\n').count() + 1,
            name: name.to_owned(),
        }));
    }
    imports
}

/// `text` without its comments nor what its strings say, nor the blanks they leave at the end of
/// a line.
fn code_lines(text: &str) -> String {
    let mut in_block_comment = false;
    text.lines()
        .map(|line| code_of(line, &mut in_block_comment).trim_end().to_owned() + "\n")
        .collect()
}

/// The names taken from the crate's root by what follows a `::` at `at` in `code`, when `left`
/// more `super` climb there: one name, or those of a list, at any depth of it. Where it ends.
fn names_at_the_root<'a>(code: &'a str, at: usize, left: usize, names: &mut Vec<(usize, &'a str)>) -> usize {
    let skip = |at: usize, skipped: fn(char) -> bool| {
        code[at..]
            .find(|c: char| !skipped(c))
            .map_or(code.len(), |found| at + found)
    };
    let at = skip(at, char::is_whitespace);
    if code[at..].starts_with('{') {
        let mut at = at + 1;
        loop {
            at = skip(at, |c| c.is_whitespace() || c == ',');
            if code[at..].starts_with('}') {
                return at + 1;
            }
            if at == code.len() {
                return at;
            }
            at = names_at_the_root(code, at, left, names);
            // The rest of the path: only its start says where it is from.
            let mut depth = 0_usize;
            let end = code[at..].find(|c| {
                match c {
                    '{' => depth += 1,
                    '}' if depth > 0 => depth -= 1,
                    ',' | '}' if depth == 0 => return true,
                    _ => {}
                }
                false
            });
            at = end.map_or(code.len(), |end| at + end);
        }
    }
    let end = skip(at, |c| c.is_alphanumeric() || c == '_');
    let name = &code[at..end];
    if name == "super" && code[end..].starts_with("::") {
        return names_at_the_root(code, end + 2, left.saturating_sub(1), names);
    }
    if left == 0 && !name.is_empty() {
        names.push((at, name));
    }
    end
}

/// The names `lib.rs` re-exports, and the module each comes from: importing one from the root is
/// importing it from its module.
fn re_exports(lib: &str) -> BTreeMap<String, String> {
    let re_export =
        Regex::new(r"(?m)^pub(?:\(crate\))? use (?:crate::)?(\w+)::([^;]+);").expect("the pattern is valid");
    // The name each path ends with, or the one it is given: not the modules on the way.
    let exported = Regex::new(r"(?:\w+\s+as\s+)?(\w+)\s*(?:[,}]|$)").expect("the pattern is valid");
    let lib = code_lines(lib);
    re_export
        .captures_iter(&lib)
        .flat_map(|found| {
            let module = found[1].to_owned();
            exported
                .captures_iter(found.get(2).expect("the group is not optional").as_str())
                .map(|name| (name[1].to_owned(), module.clone()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What breaks the order `layers`, but for `known`: `sources` is each source's module, path and text.
fn problems(layers: &[Layer], known: &[(&str, &str)], sources: &[(String, String, String)]) -> Vec<String> {
    let listed: Vec<(&str, usize)> = layers
        .iter()
        .enumerate()
        .flat_map(|(at, layer)| layer.modules.iter().map(move |module| (*module, at)))
        .collect();
    let place = |module: &str| listed.iter().position(|(listed, _)| *listed == module);
    let re_exported = sources
        .iter()
        .find(|(module, ..)| module == ROOT)
        .map_or_else(BTreeMap::new, |(_, _, text)| re_exports(text));
    let modules: BTreeSet<&str> = sources.iter().map(|(module, ..)| module.as_str()).collect();
    let mut problems = Vec::new();
    for module in &modules {
        if place(module).is_none() {
            problems.push(format!(
                "`{module}` is in no layer: list it in LAYERS (xtask/src/layers.rs), above all it imports"
            ));
        }
    }
    for (listed, _) in &listed {
        if !modules.contains(listed) {
            problems.push(format!("LAYERS lists `{listed}`, which is no module: remove it"));
        }
    }
    let mut met = BTreeSet::new();
    for (module, path, text) in sources {
        let Some(from) = place(module) else { continue };
        for Import { line, name } in imports(text, depth(path)) {
            let target = if modules.contains(name.as_str()) {
                name.as_str()
            } else {
                re_exported.get(&name).map_or(ROOT, String::as_str)
            };
            let Some(to) = place(target).filter(|to| *to != from) else {
                continue;
            };
            let why = if to < from {
                "which is above it".to_owned()
            } else if listed[to].1 == listed[from].1 && layers[listed[to].1].apart {
                format!(
                    "another of the {}, which know none of each other",
                    layers[listed[to].1].name
                )
            } else {
                continue;
            };
            if let Some(known) = known.iter().find(|known| **known == (module.as_str(), target)) {
                met.insert(*known);
                continue;
            }
            problems.push(format!(
                "{path}:{line}: `{module}` imports `{name}` from `{target}`, {why}"
            ));
        }
    }
    for (from, to) in known.iter().filter(|known| !met.contains(*known)) {
        problems.push(format!(
            "`{from}` no longer imports from `{to}`: remove it from NOT_YET_CUT (xtask/src/layers.rs)"
        ));
    }
    problems
}

/// Fails on every import that goes up, on a module in no layer, and on a [`NOT_YET_CUT`] entry
/// that is not needed any more.
pub fn check_layers(root: &Path) -> Result<()> {
    let app = root.join(APP);
    let mut sources = Vec::new();
    for path in rust_files(&app)? {
        let inside = path.strip_prefix(&app).expect("under the app's sources");
        let first = inside.iter().next().expect("a file has a name");
        let module = Path::new(first)
            .file_stem()
            .expect("a file has a name")
            .to_string_lossy()
            .into_owned();
        // The binary: another crate, which only uses the app's.
        if module == "main" {
            continue;
        }
        let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let relative = format!("{APP}/{}", inside.to_string_lossy().replace('\\', "/"));
        sources.push((module, relative, text));
    }
    let problems = problems(LAYERS, NOT_YET_CUT, &sources);
    if problems.is_empty() {
        return Ok(());
    }
    let mut order = String::new();
    for layer in LAYERS {
        let _ = write!(order, "\n    {}: {}", layer.name, layer.modules.join(", "));
    }
    bail!(
        "the app's modules import only from those after them, and the pages from none of each other \
         (docs/architecture/app-crate.md):{order}\n{}",
        problems.join("\n")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<String> {
        imports(text, 1).into_iter().map(|import| import.name).collect()
    }

    /// `modules` in one layer, in order.
    fn one_layer(modules: &'static [&'static str]) -> [Layer; 1] {
        [Layer {
            name: "app",
            modules,
            apart: false,
        }]
    }

    /// `(module, text)` sources, each in a file of its module's name.
    fn sources(sources: &[(&str, &str)]) -> Vec<(String, String, String)> {
        sources
            .iter()
            .map(|(module, text)| ((*module).to_owned(), format!("{module}.rs"), (*text).to_owned()))
            .collect()
    }

    #[test]
    fn a_path_names_the_module_it_starts_at() {
        assert_eq!(names("use crate::state::{Bridge, Row};"), ["state"]);
        assert_eq!(names("let at = crate::item::short_time(at);"), ["item"]);
        assert_eq!(
            names("use crate::{Setup, state::{Bridge, Row}, text};"),
            ["Setup", "state", "text"]
        );
        assert_eq!(names("use crate::{\n    a,\n    b::C,\n};"), ["a", "b"]);
    }

    #[test]
    fn climbing_to_the_root_is_starting_there() {
        assert_eq!(names("use super::shell::Shell;"), ["shell"]);
        assert_eq!(names("use super::{shell::Shell, text};"), ["shell", "text"]);
        // The file's tests, one module down: `super` is the module itself, until they end.
        let tests = "mod tests {\n    use super::own;\n    use super::super::shell;\n}\n";
        assert_eq!(names(tests), ["shell"]);
        assert_eq!(names(&format!("{tests}use super::page;\n")), ["shell", "page"]);
        // A comment after a brace hides neither the module nor its end.
        let commented = "mod tests { // what holds\n    use super::own;\n} // tests\nuse super::page;\n";
        assert_eq!(names(commented), ["page"]);
        let deep = |text| {
            imports(text, 2)
                .into_iter()
                .map(|import| import.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(deep("use super::own;\nuse super::super::shell;"), ["shell"]);
        assert_eq!(deep("use super::{Row, super::shell::Shell};"), ["shell"]);
        assert_eq!(
            deep("use super::{super::{page::{A, B}, text}, own::{C, D}, super::state};"),
            ["page", "text", "state"]
        );
    }

    #[test]
    fn a_file_is_as_deep_as_the_modules_that_hold_it() {
        for (path, modules) in [
            ("lib.rs", 0),
            ("state.rs", 1),
            ("state/mod.rs", 1),
            ("state/groups.rs", 2),
            ("item/sections/mod.rs", 2),
        ] {
            assert_eq!(depth(path), modules, "{path}");
            assert_eq!(depth(&format!("{APP}/{path}")), modules, "{path}");
        }
    }

    #[test]
    fn comments_strings_and_visibilities_are_no_imports() {
        for code in [
            "// crate::shell",
            "/// [`crate::shell`]",
            "/* crate::shell */",
            r#"let said = "crate::shell";"#,
            "pub(crate) fn a() {}",
            "use gargouille_ui::Tab;",
        ] {
            assert_eq!(names(code), Vec::<String>::new(), "{code}");
        }
    }

    #[test]
    fn an_import_says_its_line_in_a_list_too() {
        let lines: Vec<_> = imports("\nuse crate::{\n    a,\n    b,\n};\n", 1)
            .into_iter()
            .map(|import| import.line)
            .collect();
        assert_eq!(lines, [3, 4]);
    }

    #[test]
    fn a_module_imports_only_from_those_after_it() {
        let layers = one_layer(&[ROOT, "page", "state"]);
        let good = sources(&[
            (ROOT, "use crate::page::Page;"),
            ("page", "use crate::state::Row;"),
            ("state", "use crate::state::own;"),
        ]);
        assert_eq!(problems(&layers, &[], &good), Vec::<String>::new());

        let bad = sources(&[(ROOT, ""), ("page", ""), ("state", "\nuse crate::page::Page;")]);
        assert_eq!(
            problems(&layers, &[], &bad),
            ["state.rs:2: `state` imports `page` from `page`, which is above it"]
        );
        assert_eq!(problems(&layers, &[("state", "page")], &bad), Vec::<String>::new());
    }

    #[test]
    fn the_modules_of_a_layer_apart_import_none_of_each_other() {
        let layer = |name, modules, apart| Layer { name, modules, apart };
        let layers = [
            layer("app", &[ROOT][..], false),
            layer("pages", &["one", "other"][..], true),
            layer("parts", &["part", "piece"][..], false),
        ];
        let crossed = sources(&[
            (ROOT, "use crate::one::One;"),
            ("one", "use crate::{other::Other, part::Part};"),
            ("other", "use crate::piece::Piece;"),
            ("part", "use crate::piece::Piece;"),
            ("piece", ""),
        ]);
        assert_eq!(
            problems(&layers, &[], &crossed),
            ["one.rs:1: `one` imports `other` from `other`, another of the pages, which know none of each other"]
        );
    }

    #[test]
    fn what_the_root_re_exports_is_its_modules() {
        let layers = one_layer(&[ROOT, "page", "common"]);
        let re_exported = sources(&[
            (ROOT, "pub(crate) use common::{text, other};\npub struct Workspace;"),
            ("page", "use crate::{other, text};"),
            ("common", ""),
        ]);
        assert_eq!(problems(&layers, &[], &re_exported), Vec::<String>::new());

        let own = sources(&[
            (ROOT, "pub struct Workspace;"),
            ("page", "use crate::Workspace;"),
            ("common", ""),
        ]);
        assert_eq!(
            problems(&layers, &[], &own),
            ["page.rs:1: `page` imports `Workspace` from `lib`, which is above it"]
        );
    }

    #[test]
    fn a_re_export_is_the_name_at_its_end() {
        let of = |lib: &str| re_exports(lib).into_keys().collect::<Vec<_>>();
        assert_eq!(of("pub(crate) use common::words::text;"), ["text"]);
        assert_eq!(of("pub use a::{b::C, d::{E, F as G}};"), ["C", "E", "G"]);
        assert_eq!(of("// pub use a::B;\n/* pub use a::C; */"), Vec::<String>::new());
    }

    #[test]
    fn a_link_cut_leaves_the_list_and_a_module_enters_it() {
        let cut = sources(&[(ROOT, ""), ("page", ""), ("new", "")]);
        let said = problems(&one_layer(&[ROOT, "page", "gone"]), &[("page", ROOT)], &cut);
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said[0].contains("`new` is in no layer"), "{said:?}");
        assert!(said[1].contains("LAYERS lists `gone`"), "{said:?}");
        assert!(said[2].contains("`page` no longer imports from `lib`"), "{said:?}");
    }
}
