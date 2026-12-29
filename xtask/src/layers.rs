//! `check-layers`: the app's folders are layers, and depend on each other in one direction only
//! (docs/architecture/app-crate.md).
//!
//! Each folder of `crates/gargouille/src` is a layer of [`LAYERS`], and each file or folder in it a
//! module of that layer: where a file is says what it may import. The compiler accepts cycles
//! inside a crate; they keep a module from being understood, tested or moved alone.
//!
//! The engine's modules are not layers all told; those of [`SESSIONS`] are, a session's from its
//! agent down to what is read of it (docs/architecture/engine-git.md).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use regex::Regex;

use crate::ui_check::{code_of, rust_files};

/// The app's sources.
const APP: &str = "crates/gargouille/src";

/// What the modules of a layer may import from each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    /// Nothing: what two of them need is in a layer below.
    Apart,
    /// Each other, but never both ways, even through others.
    OneWay,
    /// Anything: the layer is one module, whose files are its own.
    Whole,
}

/// The app's layers, top to bottom, by their folder: one imports only from those after it. The
/// crate's root (`lib.rs`) is above them all.
const LAYERS: &[(&str, Within)] = &[
    // What runs: starting, the main window, the background.
    ("app", Within::OneWay),
    // The window's frame and what is around its pages.
    ("shell", Within::Whole),
    // What a tab, a list or a dialog shows. The shell puts them together: a page knows no other.
    ("pages", Within::Apart),
    // What the pages are made of.
    ("parts", Within::OneWay),
    // The bridge to the engine, the models the pages draw and the stores.
    ("state", Within::Whole),
    // The app's files.
    ("config", Within::OneWay),
    // What knows none of the above.
    ("common", Within::Whole),
];

/// The engine's sources.
const ENGINE: &str = "crates/engine/src";

/// The engine's modules a session goes through, top to bottom: one imports only from those after
/// it. The others may import any of them, and are imported by them.
const SESSIONS: &[&str] = &["agents", "workspace", "git", "session"];

/// A path from the crate's root: `crate::a::b…`, each of `crate::a::{b, c}`, or either through
/// as many `super` as it takes to climb there.
#[derive(Debug, PartialEq, Eq)]
struct Import {
    line: usize,
    /// Its names, from the root: `["a", "b"]`.
    path: Vec<String>,
}

/// The modules that hold what the file at `path` (in the crate's sources) declares: none for the
/// root, `["state"]` for `state/mod.rs`, `["state", "groups"]` for `state/groups.rs`.
fn module_of(path: &str) -> Vec<String> {
    let path = path.strip_suffix(".rs").unwrap_or(path);
    let path = path.strip_suffix("/mod").unwrap_or(path);
    if path == "lib" {
        return Vec::new();
    }
    path.split('/').map(str::to_owned).collect()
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

/// Every path of `text` that starts at the crate's root, tests' included: they move with their
/// module. `module` holds the file's own code ([`module_of`]).
fn imports(text: &str, module: &[String]) -> Vec<Import> {
    let code = code_lines(text);
    let start = Regex::new(r"\b(?:crate|super)::").expect("the pattern is valid");
    let mut found = Vec::new();
    // Where the last path read ends: a `super` inside it is part of it.
    let mut read = 0;
    for path in start.find_iter(&code) {
        if path.start() < read {
            continue;
        }
        if path.as_str() == "crate::" {
            read = paths(&code, path.end(), Vec::new(), &mut found);
        } else {
            let mut from = module.to_vec();
            from.extend(vec!["mod".to_owned(); written_inside(&code, path.start())]);
            read = paths(&code, path.start(), from, &mut found);
        }
    }
    found
        .into_iter()
        .map(|(at, path)| Import {
            line: code[..at].matches('\n').count() + 1,
            path,
        })
        .collect()
}

/// `text` without its comments nor what its strings say, nor the blanks they leave at the end of
/// a line.
fn code_lines(text: &str) -> String {
    let mut in_block_comment = false;
    text.lines()
        .map(|line| code_of(line, &mut in_block_comment).trim_end().to_owned() + "\n")
        .collect()
}

/// The paths `code` goes on with at `at`, after those of `path`: one, or each of a list, at any
/// depth of it; with where each ends. Where they all end.
fn paths(code: &str, mut at: usize, mut path: Vec<String>, found: &mut Vec<(usize, Vec<String>)>) -> usize {
    let skip = |at: usize, skipped: fn(char) -> bool| {
        code[at..]
            .find(|c: char| !skipped(c))
            .map_or(code.len(), |found| at + found)
    };
    loop {
        at = skip(at, char::is_whitespace);
        if code[at..].starts_with('{') {
            at += 1;
            loop {
                at = skip(at, |c| c.is_whitespace() || c == ',');
                if at == code.len() {
                    return at;
                }
                if code[at..].starts_with('}') {
                    return at + 1;
                }
                at = paths(code, at, path.clone(), found);
                // What follows the path: the name it is given (`as other`), or a glob's `*`.
                at = skip(at, |c| c != ',' && c != '}');
            }
        }
        let end = skip(at, |c| c.is_alphanumeric() || c == '_');
        match &code[at..end] {
            "super" => {
                path.pop();
            }
            "self" | "" => {}
            name => path.push(name.to_owned()),
        }
        if at == end || !code[end..].starts_with("::") {
            found.push((at, path));
            return end;
        }
        at = end + 2;
    }
}

/// The names `lib.rs` re-exports, and the path of each: importing one from the root is importing
/// it from its module.
fn re_exports(lib: &str) -> BTreeMap<String, Vec<String>> {
    let re_export = Regex::new(r"(?m)^pub(?:\(crate\))? use (?:crate::)?").expect("the pattern is valid");
    let lib = code_lines(lib);
    let mut found = Vec::new();
    for start in re_export.find_iter(&lib) {
        paths(&lib, start.end(), Vec::new(), &mut found);
    }
    let renamed = Regex::new(r"^\w+\s+as\s+(\w+)").expect("the pattern is valid");
    found
        .into_iter()
        .filter_map(|(at, path)| {
            let name = renamed
                .captures(&lib[at..])
                .map_or_else(|| path.last().cloned(), |given| Some(given[1].to_owned()))?;
            Some((name, path))
        })
        .collect()
}

/// A module of the app, as the layers see it: its layer's place in [`LAYERS`] and its name in it
/// (the layer's own when it is whole). The root is above them all.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Module {
    layer: Option<usize>,
    name: String,
}

impl Module {
    /// The module `path` leads to; `None` when it is in no layer.
    fn at(path: &[String]) -> Option<Self> {
        let Some(folder) = path.first() else {
            return Some(Self {
                layer: None,
                name: "lib".to_owned(),
            });
        };
        let layer = LAYERS.iter().position(|(name, _)| name == folder)?;
        let name = match (LAYERS[layer].1, path.get(1)) {
            (Within::Whole, _) | (_, None) => folder.clone(),
            (_, Some(module)) => format!("{folder}/{module}"),
        };
        Some(Self {
            layer: Some(layer),
            name,
        })
    }

    /// Whether it is a layer of several modules, itself (its `mod.rs`), not one of them.
    fn is_a_layer_of_several(&self) -> bool {
        self.layer
            .is_some_and(|layer| LAYERS[layer].1 != Within::Whole && LAYERS[layer].0 == self.name)
    }
}

/// What breaks the order: `sources` is each source's path in the crate's sources, and its text.
fn problems(sources: &[(String, String)]) -> Vec<String> {
    let re_exported = re_exports_of(sources);
    // What a layer is imported by. The layer itself is none of them, unless it is one module: its
    // `mod.rs` only names the others, and all of them at once would hide which.
    let modules: BTreeSet<Module> = sources
        .iter()
        .filter_map(|(path, _)| Module::at(&module_of(path)))
        .filter(|module| !module.is_a_layer_of_several())
        .collect();
    let mut problems = Vec::new();
    // Who imports whom in a layer that goes one way, and where first.
    let mut within: BTreeMap<(Module, Module), String> = BTreeMap::new();
    for (path, text) in sources {
        let module = module_of(path);
        let Some(from) = Module::at(&module) else {
            problems.push(format!("{path}: in no layer: move it into the folder of one"));
            continue;
        };
        for Import { line, path: names } in imports(text, &module) {
            let folder = |names: &[String]| {
                names
                    .first()
                    .is_some_and(|name| LAYERS.iter().any(|(layer, _)| layer == name))
            };
            // What is neither in a layer nor re-exported from one is the root's own, another
            // crate's re-exported there too.
            let root = Vec::new();
            let target = if folder(&names) {
                &names
            } else {
                names
                    .first()
                    .and_then(|name| re_exported.get(name))
                    .filter(|path| folder(path))
                    .unwrap_or(&root)
            };
            let to = Module::at(target).expect("the root, or a path into a layer");
            if to == from {
                continue;
            }
            let said = format!("{path}:{line}: `{}` imports `{}`", from.name, names.join("::"));
            if to.layer < from.layer {
                problems.push(format!("{said} from `{}`, which is above it", to.name));
            } else if to.layer.is_some() && !modules.contains(&to) {
                problems.push(format!(
                    "{said}, no module of its layer: import what it holds from its own"
                ));
            } else if let Some(layer) = to.layer
                && to.layer == from.layer
            {
                match LAYERS[layer].1 {
                    Within::Apart => problems.push(format!(
                        "{said}, another of the {}, which know none of each other",
                        LAYERS[layer].0
                    )),
                    Within::OneWay => {
                        within.entry((from.clone(), to)).or_insert(said);
                    }
                    Within::Whole => {}
                }
            }
        }
    }
    for ((from, to), said) in &within {
        if reaches(to, from, &within) {
            problems.push(format!("{said}, which imports it back, itself or through others"));
        }
    }
    problems
}

/// Whether `from` imports `to`, itself or through others, as `imports` says.
fn reaches(from: &Module, to: &Module, imports: &BTreeMap<(Module, Module), String>) -> bool {
    let mut seen = BTreeSet::from([from]);
    let mut next = vec![from];
    while let Some(module) = next.pop() {
        if module == to {
            return true;
        }
        let imported = imports
            .keys()
            .filter(|(by, _)| by == module)
            .map(|(_, imported)| imported);
        next.extend(imported.filter(|imported| seen.insert(imported)));
    }
    false
}

/// The imports of `sources` that go up `order`, a module importing one before it: named from its
/// own module, or re-exported from the root.
fn climbing(sources: &[(String, String)], order: &[&str]) -> Vec<String> {
    let re_exported = re_exports_of(sources);
    let place = |path: &[String]| {
        let module = path.first()?;
        order.iter().position(|name| name == module)
    };
    let mut problems = Vec::new();
    for (path, text) in sources {
        let module = module_of(path);
        let Some(from) = place(&module) else { continue };
        for Import { line, path: names } in imports(text, &module) {
            let to = place(&names).or_else(|| place(re_exported.get(names.first()?)?));
            if let Some(to) = to.filter(|to| *to < from) {
                problems.push(format!(
                    "{path}:{line}: `{}` imports `{}` from `{}`, which is above it",
                    order[from],
                    names.join("::"),
                    order[to]
                ));
            }
        }
    }
    problems
}

/// What the crate of `sources` re-exports from its root ([`re_exports`]).
fn re_exports_of(sources: &[(String, String)]) -> BTreeMap<String, Vec<String>> {
    sources
        .iter()
        .find(|(path, _)| path == "lib.rs")
        .map_or_else(BTreeMap::new, |(_, text)| re_exports(text))
}

/// The sources under `folder`, each with its path in it. Not the binary (`main.rs`): another
/// crate, which only uses the library.
fn sources(folder: &Path) -> Result<Vec<(String, String)>> {
    let mut sources = Vec::new();
    for path in rust_files(folder)? {
        let inside = path.strip_prefix(folder).expect("under the folder");
        let inside = inside.to_string_lossy().replace('\\', "/");
        if inside == "main.rs" {
            continue;
        }
        let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        sources.push((inside, text));
    }
    Ok(sources)
}

/// Fails on every import that goes up, on two modules that import each other, on a page that
/// imports another, and on a file in no layer.
pub fn check_layers(root: &Path) -> Result<()> {
    let climbing = climbing(&sources(&root.join(ENGINE))?, SESSIONS);
    if !climbing.is_empty() {
        bail!(
            "in {ENGINE}, a session's modules import only from those after them ({}) \
             (docs/architecture/engine-git.md):\n{}",
            SESSIONS.join(", "),
            climbing.join("\n")
        );
    }
    let problems = problems(&sources(&root.join(APP))?);
    if problems.is_empty() {
        return Ok(());
    }
    let order: Vec<&str> = LAYERS.iter().map(|(name, _)| *name).collect();
    bail!(
        "in {APP}, a folder imports only from those after it ({}), and a page from no other \
         (docs/architecture/app-crate.md):\n{}",
        order.join(", "),
        problems.join("\n")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paths of `text`, the code of `module` (`a/b`).
    fn names(module: &str, text: &str) -> Vec<String> {
        imports(text, &module_of(module))
            .into_iter()
            .map(|import| import.path.join("::"))
            .collect()
    }

    fn said(sources: &[(&str, &str)]) -> Vec<String> {
        let sources: Vec<_> = sources
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
            .collect();
        problems(&sources)
    }

    #[test]
    fn a_session_s_modules_go_one_way() {
        let climbs = |path: &str, code: &str| {
            let lib = "pub use agents::{AgentsConfig, look_at_file};\n".to_owned();
            let sources = [("lib.rs".to_owned(), lib), (path.to_owned(), code.to_owned())];
            climbing(&sources, SESSIONS)
        };
        for (path, code) in [
            ("agents/mod.rs", "use crate::workspace::Workspace;"),
            (
                "workspace/links.rs",
                "use super::turns;\nuse crate::{git, session::said};",
            ),
            ("git/repo.rs", "use super::process::Git;\nuse crate::Shared;"),
            ("round.rs", "use crate::agents;"),
            ("git/mod.rs", "use crate::items;"),
        ] {
            assert_eq!(climbs(path, code), Vec::<String>::new(), "{path}: {code}");
        }
        assert_eq!(
            climbs("git/repo.rs", "\nuse crate::agents::written;"),
            ["git/repo.rs:2: `git` imports `agents::written` from `agents`, which is above it"]
        );
        assert_eq!(climbs("session/home.rs", "use crate::git::repo;").len(), 1);
        assert_eq!(climbs("git/mod.rs", "use crate::AgentsConfig;").len(), 1, "re-exported");
    }

    #[test]
    fn a_path_is_read_from_the_root_each_of_a_list() {
        let at = "pages/inbox.rs";
        assert_eq!(names(at, "use crate::state::Bridge;"), ["state::Bridge"]);
        assert_eq!(
            names(at, "let at = crate::parts::item::time(at);"),
            ["parts::item::time"]
        );
        assert_eq!(
            names(
                at,
                "use crate::{\n    Setup,\n    state::{Bridge, list::{Row as Line, *}},\n    text,\n};"
            ),
            ["Setup", "state::Bridge", "state::list::Row", "state::list", "text"]
        );
    }

    #[test]
    fn climbing_is_reading_from_where_the_file_is() {
        let at = "pages/inbox.rs";
        assert_eq!(names(at, "use super::views::Page;"), ["pages::views::Page"]);
        assert_eq!(
            names(at, "use super::{views::Page, super::{shell::Shell, text}};"),
            ["pages::views::Page", "shell::Shell", "text"]
        );
        assert_eq!(names("pages/views/mod.rs", "use super::super::shell;"), ["shell"]);
        assert_eq!(names("pages/views/form.rs", "use super::Page;"), ["pages::views::Page"]);
        // The file's tests, one module down: `super` is the module itself, until they end.
        let tests = "mod tests { // what holds\n    use super::own;\n    use super::super::views;\n} // tests\n";
        assert_eq!(names(at, tests), ["pages::inbox::own", "pages::views"]);
        assert_eq!(names(at, &format!("{tests}use super::page;\n"))[2], "pages::page");
    }

    #[test]
    fn a_file_is_in_the_modules_of_its_path() {
        let none: [&str; 0] = [];
        assert_eq!(module_of("lib.rs"), none);
        assert_eq!(module_of("state/mod.rs"), ["state"]);
        assert_eq!(module_of("pages/inbox.rs"), ["pages", "inbox"]);
        assert_eq!(module_of("parts/item/sections/mod.rs"), ["parts", "item", "sections"]);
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
            assert_eq!(names("state/mod.rs", code), Vec::<String>::new(), "{code}");
        }
    }

    #[test]
    fn an_import_says_its_line_in_a_list_too() {
        let lines: Vec<_> = imports("\nuse crate::{\n    a,\n    b,\n};\n", &[])
            .into_iter()
            .map(|import| import.line)
            .collect();
        assert_eq!(lines, [3, 4]);
    }

    #[test]
    fn a_layer_imports_only_from_those_below_it() {
        let shell = ("shell/mod.rs", "use crate::pages::inbox::Inbox;");
        let good = [
            ("lib.rs", "use crate::shell::Shell;"),
            shell,
            ("pages/inbox.rs", "use crate::state::Row;"),
            ("state/mod.rs", "use self::list::Row;"),
        ];
        assert_eq!(said(&good), Vec::<String>::new());
        assert_eq!(
            said(&[shell, ("pages/inbox.rs", "\nuse crate::shell::Shell;")]),
            ["pages/inbox.rs:2: `pages/inbox` imports `shell::Shell` from `shell`, which is above it"]
        );
        // Through where it is, too.
        assert_eq!(
            said(&[shell, ("pages/inbox.rs", "use super::super::shell::Shell;")]).len(),
            1
        );
    }

    #[test]
    fn a_page_imports_no_other() {
        assert_eq!(
            said(&[
                (
                    "pages/inbox.rs",
                    "use crate::parts::item::Panel;\nuse super::views::Page;"
                ),
                ("pages/views/mod.rs", "mod form;"),
                ("pages/views/form.rs", "use super::Page;"),
                ("parts/item/mod.rs", ""),
            ]),
            [
                "pages/inbox.rs:2: `pages/inbox` imports `pages::views::Page`, another of the pages, which know none of each other"
            ]
        );
    }

    #[test]
    fn the_modules_of_a_layer_go_one_way() {
        let menu = ("parts/item_menu.rs", "use crate::parts::images::Image;");
        let images = ("parts/images.rs", "use crate::parts::tell::told;");
        assert_eq!(said(&[menu, images, ("parts/tell.rs", "")]), Vec::<String>::new());
        // Back through another: each import of the cycle is said.
        let back = said(&[menu, images, ("parts/tell.rs", "use super::item_menu::Menu;")]);
        assert_eq!(back.len(), 3, "{back:?}");
        assert!(
            back.iter()
                .all(|said| said.ends_with("which imports it back, itself or through others")),
            "{back:?}"
        );
        // The files of a layer that is one module are its own business.
        assert_eq!(
            said(&[("state/a.rs", "use super::b::B;"), ("state/b.rs", "use super::a::A;")]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn what_the_root_re_exports_is_its_modules() {
        let root = (
            "lib.rs",
            "pub(crate) use common::words::text;\npub use app::workspace::Workspace;",
        );
        let (words, workspace) = (("common/words.rs", ""), ("app/workspace.rs", ""));
        assert_eq!(
            said(&[root, words, workspace, ("state/mod.rs", "use crate::text;")]),
            Vec::<String>::new()
        );
        assert_eq!(
            said(&[
                root,
                words,
                workspace,
                ("state/mod.rs", "use crate::{Workspace, start};")
            ]),
            [
                "state/mod.rs:1: `state` imports `Workspace` from `app/workspace`, which is above it",
                "state/mod.rs:1: `state` imports `start` from `lib`, which is above it"
            ]
        );
    }

    /// Another crate's name re-exported by the root is the root's: no layer imports it from there.
    #[test]
    fn what_the_root_re_exports_of_another_crate_is_its_own() {
        assert_eq!(
            said(&[
                (
                    "lib.rs",
                    "pub use gargouille_ui::Tab;\npub use other::state::Row as Line;"
                ),
                ("state/mod.rs", "use crate::{Line, Tab};")
            ]),
            [
                "state/mod.rs:1: `state` imports `Line` from `lib`, which is above it",
                "state/mod.rs:1: `state` imports `Tab` from `lib`, which is above it"
            ]
        );
    }

    /// All of a layer at once says none of its modules: what is used of them would go unseen.
    #[test]
    fn a_layer_of_several_modules_is_not_imported_whole() {
        let parts = [("parts/mod.rs", "pub mod item_menu;"), ("parts/item_menu.rs", "")];
        for (path, text, name) in [
            ("parts/tell.rs", "use super::*;", "parts/tell"),
            ("parts/tell.rs", "use crate::parts;", "parts/tell"),
            ("parts/tell.rs", "use super::{self as all};", "parts/tell"),
            ("shell/mod.rs", "use crate::parts::*;", "shell"),
        ] {
            assert_eq!(
                said(&[parts[0], parts[1], (path, text)]),
                [format!(
                    "{path}:1: `{name}` imports `parts`, no module of its layer: import what it holds from its own"
                )],
                "{text}"
            );
        }
        // One that is a single module is imported so, and a module's own tests see all of it.
        let tests = "mod tests {\n    use super::*;\n}\n";
        assert_eq!(
            said(&[
                ("state/mod.rs", ""),
                ("parts/mod.rs", tests),
                ("parts/tell.rs", &format!("use crate::state::*;\n{tests}")),
            ]),
            Vec::<String>::new()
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
    fn a_file_is_in_a_layer_and_a_layer_re_exports_nothing_of_its_modules() {
        assert_eq!(
            said(&[("update.rs", ""), ("extra/mod.rs", "")]),
            [
                "update.rs: in no layer: move it into the folder of one",
                "extra/mod.rs: in no layer: move it into the folder of one"
            ]
        );
        assert_eq!(
            said(&[
                ("pages/mod.rs", ""),
                ("pages/inbox.rs", ""),
                ("shell/mod.rs", "use crate::pages::Inbox;")
            ]),
            [
                "shell/mod.rs:1: `shell` imports `pages::Inbox`, no module of its layer: import what it holds from its own"
            ]
        );
    }
}
