//! `check-ui`: the rules of the design system the compiler cannot see (docs/design.md).
//!
//! - Sizes come from `gargouille_ui::tokens`: no numbered size helpers (`p_3`, `gap_2`, `w_64`,
//!   `text_sm`, `rounded_md`) in the app or the components. Clippy refuses raw `px` and `rems`.
//! - The app uses gpui-kit's components only through `gargouille-ui`.
//! - Code is drawn in the code font the user chose: `code_font(cx)` or `Label::code`, never
//!   `.typography(Typography::Mono)`, which keeps the bundled family.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use regex::Regex;

/// The sources checked, from the workspace root.
const CHECKED: &[&str] = &["crates/gargouille/src", "crates/ui/src"];

/// Where sizes are written as numbers: the tokens themselves.
const TOKENS: &str = "crates/ui/src/tokens.rs";

/// The app's sources, which reach gpui-kit's components through `gargouille-ui` only.
const APP: &str = "crates/gargouille/src";

/// Files of the app still drawn with gpui-kit directly, until they move onto `gargouille-ui`
/// (#110): exempt from both rules. An entry that no longer breaks a rule is an error: remove it.
const NOT_YET_MOVED: &[&str] = &[
    "crates/gargouille/src/app/workspace.rs",
    "crates/gargouille/src/shell/status/mod.rs",
];

/// Code drawn in the bundled family rather than the user's code font.
const BUNDLED_MONO: &str =
    "code in the bundled family: use code_font(cx) or Label::code, which follow the user's code font";

/// A rule broken on one line.
#[derive(Debug, PartialEq, Eq)]
struct Finding {
    line: usize,
    rule: &'static str,
    text: String,
}

struct Rules {
    size_helper: Regex,
    kit_component: Regex,
    kit_component_in_braces: Regex,
    bundled_mono: Regex,
}

impl Rules {
    fn new() -> Self {
        Self {
            // gpui's numbered helpers (`_0` is no size, `_full` and fractions are relative).
            size_helper: Regex::new(
                r"\.(p|px|py|pt|pb|pl|pr|m|mx|my|mt|mb|ml|mr|gap|gap_x|gap_y|w|h|size|min_w|min_h|max_w|max_h|min_size|max_size|inset|top|bottom|left|right)_(neg_)?(0p5|1p5|2p5|3p5|[1-9][0-9]*|px)\(|\.text_(xs|sm|base|lg|xl|[2-9]xl)\(|\.rounded_((t|b|l|r|tl|tr|bl|br)_)?(xs|sm|md|lg|xl|[2-9]xl)\(",
            )
            .expect("the pattern is valid"),
            kit_component: Regex::new(r"\bgpui_kit::component\b|\bgpui_component\b").expect("the pattern is valid"),
            // `use gpui_kit::{component::…, …}`, on one line or as rustfmt splits it.
            kit_component_in_braces: Regex::new(r"\bgpui_kit::\s*\{[^}]*\bcomponent\b").expect("the pattern is valid"),
            bundled_mono: Regex::new(r"\.typography\(\s*(tokens::)?Typography::Mono\s*\)").expect("the pattern is valid"),
        }
    }

    /// The rules `text` breaks, `in_app` when it is a source of the app.
    fn check(&self, text: &str, in_app: bool) -> Vec<Finding> {
        let mut findings = Vec::new();
        let mut in_block_comment = false;
        for (index, line) in text.lines().enumerate() {
            let code = code_of(line, &mut in_block_comment);
            let code = code.trim();
            if code.is_empty() {
                continue;
            }
            let mut found = |rule| {
                findings.push(Finding {
                    line: index + 1,
                    rule,
                    text: code.to_owned(),
                });
            };
            if self.size_helper.is_match(code) {
                found("a numbered size helper: use gargouille_ui::tokens");
            }
            if in_app && self.kit_component.is_match(code) {
                found("a gpui-kit component in the app: use gargouille-ui");
            }
            if self.bundled_mono.is_match(code) {
                found(BUNDLED_MONO);
            }
        }
        if in_app {
            let code: String = {
                let mut in_block_comment = false;
                text.lines()
                    .map(|line| code_of(line, &mut in_block_comment) + "\n")
                    .collect()
            };
            for found in self.kit_component_in_braces.find_iter(&code) {
                let line = code[..found.start()].matches('\n').count() + 1;
                if !findings.iter().any(|finding: &Finding| finding.line == line) {
                    findings.push(Finding {
                        line,
                        rule: "a gpui-kit component in the app: use gargouille-ui",
                        text: found.as_str().split_whitespace().collect::<Vec<_>>().join(" "),
                    });
                }
            }
        }
        findings
    }
}

/// The code of `line`: without comments, and with string literals emptied, so neither counts.
/// `in_block_comment` carries a `/* … */` comment over lines.
pub(crate) fn code_of(line: &str, in_block_comment: &mut bool) -> String {
    let mut code = String::new();
    let mut chars = line.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if *in_block_comment {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                *in_block_comment = false;
            }
        } else if in_string {
            match c {
                '\\' => {
                    chars.next();
                }
                '"' => {
                    in_string = false;
                    code.push('"');
                }
                _ => {}
            }
        } else {
            match (c, chars.peek()) {
                ('/', Some('/')) => break,
                ('/', Some('*')) => {
                    chars.next();
                    *in_block_comment = true;
                }
                ('"', _) => {
                    in_string = true;
                    code.push('"');
                }
                _ => code.push(c),
            }
        }
    }
    code
}

/// Fails on every line that breaks a rule, and on every [`NOT_YET_MOVED`] entry that breaks none.
pub fn check_ui(root: &Path) -> Result<()> {
    let rules = Rules::new();
    let mut report = Vec::new();
    let mut still_needed = Vec::new();
    for dir in CHECKED {
        for path in rust_files(&root.join(dir))? {
            let relative = path
                .strip_prefix(root)
                .expect("under the root")
                .to_string_lossy()
                .replace('\\', "/");
            if relative == TOKENS {
                continue;
            }
            let text = fs::read_to_string(&path).with_context(|| format!("reading {relative}"))?;
            let findings = rules.check(&text, relative.starts_with(APP));
            if NOT_YET_MOVED.contains(&relative.as_str()) {
                if !findings.is_empty() {
                    still_needed.push(relative);
                }
                continue;
            }
            report.extend(
                findings
                    .into_iter()
                    .map(|finding| format!("{relative}:{}: {}\n    {}", finding.line, finding.rule, finding.text)),
            );
        }
    }
    let stale: Vec<_> = NOT_YET_MOVED
        .iter()
        .filter(|path| !still_needed.iter().any(|needed| needed == *path))
        .collect();
    if !stale.is_empty() {
        report.push(format!(
            "xtask/src/ui_check.rs: NOT_YET_MOVED lists files that follow the rules now, remove them: {stale:?}"
        ));
    }
    if report.is_empty() {
        return Ok(());
    }
    bail!(
        "the design system's rules are broken (docs/design.md):\n{}",
        report.join("\n")
    );
}

/// The `.rs` files under `dir`, recursively, sorted.
pub(crate) fn rust_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules_broken(text: &str, in_app: bool) -> Vec<&'static str> {
        Rules::new()
            .check(text, in_app)
            .into_iter()
            .map(|finding| finding.rule)
            .collect()
    }

    #[test]
    fn numbered_helpers_are_refused() {
        for code in [
            "div().p_2()",
            ".gap_x_3()",
            ".w_64()",
            ".mt_neg_1()",
            ".mr_2()",
            ".px_1p5()",
            ".text_sm()",
            ".text_2xl()",
            ".rounded_md()",
            ".rounded_tl_lg()",
        ] {
            assert_eq!(rules_broken(code, false).len(), 1, "{code}");
        }
    }

    #[test]
    fn tokens_and_relative_sizes_are_accepted() {
        for code in [
            "div().p(Space::Lg).gap(Space::Sm)",
            ".p_0()",
            ".w_full().h_full().size_full()",
            ".w_1_2()",
            ".min_w_0()",
            ".rounded_full()",
            ".text_color(theme.foreground)",
            ".typography(Typography::Md)",
            "// .p_2() in a comment",
            "div().w_full() // .p_2() after the code",
            "/* .p_2() */ div()",
            r#"Label::new(".p_2() in a string")"#,
        ] {
            assert_eq!(rules_broken(code, false), Vec::<&str>::new(), "{code}");
        }
    }

    #[test]
    fn the_app_reaches_gpui_kits_components_through_gargouille_ui() {
        let code = "use gpui_kit::component::button::Button;";
        assert_eq!(rules_broken(code, true).len(), 1);
        assert_eq!(rules_broken(code, false), Vec::<&str>::new());
        assert_eq!(rules_broken("use gpui_kit::prelude::*;", true), Vec::<&str>::new());
        assert_eq!(
            rules_broken("use gpui_kit::{component::button::Button, div};", true).len(),
            1
        );
        assert_eq!(
            rules_broken("use gpui_kit::{\n    div,\n    component::label::Label,\n};", true).len(),
            1
        );
    }

    #[test]
    fn code_is_drawn_in_the_users_code_font() {
        for code in [
            "Label::new(sha).typography(Typography::Mono)",
            "input.typography( tokens::Typography::Mono )",
        ] {
            assert_eq!(rules_broken(code, false), [BUNDLED_MONO], "{code}");
            assert_eq!(rules_broken(code, true), [BUNDLED_MONO], "{code}");
        }
        for code in ["Label::code(sha)", "input.code_font(cx)", ".typography(Typography::Sm)"] {
            assert_eq!(rules_broken(code, false), Vec::<&str>::new(), "{code}");
        }
    }

    #[test]
    fn findings_name_their_line() {
        let findings = Rules::new().check("fn a() {}\n    div().p_4()\n", false);
        assert_eq!(findings.iter().map(|finding| finding.line).collect::<Vec<_>>(), [2]);
    }
}
