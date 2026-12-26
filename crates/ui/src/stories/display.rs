//! Stories of what a user reads.

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, FontWeight, Window, div, rems, size};

use super::Story;
use crate::tokens::{ControlSize, Space, Typography, TypographyExt as _, Width};
use crate::{
    Alert, AlertVariant, Avatar, AvatarGroup, Badge, Button, ChangeCounts, DescriptionList, Empty, Icon, IconName,
    IconSize, IconTone, Label, Markdown, Progress, Separator, Skeleton, Spinner, Tag, TagVariant,
};

#[expect(clippy::too_many_lines, reason = "one entry per story, read top to bottom")]
pub(super) fn stories() -> Vec<Story> {
    vec![
        Story {
            component: "Diff",
            name: "diff",
            size: size(rems(56.), rems(32.)),
            render: diff,
        },
        Story {
            component: "Diff",
            name: "diff-column",
            size: size(rems(56.), rems(40.)),
            render: diff_column,
        },
        Story {
            component: "DiffStat",
            name: "diff-stats",
            size: size(rems(48.), rems(20.)),
            render: diff_stats,
        },
        Story {
            component: "ChangeCounts",
            name: "change-counts",
            size: size(rems(24.), rems(11.5)),
            render: change_counts,
        },
        Story {
            component: "Markdown",
            name: "markdown",
            size: size(rems(44.), rems(30.)),
            render: markdown,
        },
        Story {
            component: "Markdown",
            name: "markdown-links",
            size: size(rems(48.), rems(25.)),
            render: markdown_links,
        },
        Story {
            component: "Markdown",
            name: "markdown-links-margin",
            size: size(rems(30.), rems(29.)),
            render: markdown_links_margin,
        },
        Story {
            component: "Icon",
            name: "icons",
            size: size(rems(30.), rems(12.)),
            render: icons,
        },
        Story {
            component: "Icon",
            name: "icons-workplace",
            size: size(rems(37.), rems(2.75)),
            render: icons_workplace,
        },
        Story {
            component: "Markdown",
            name: "markdown-forge-margin",
            size: size(rems(30.), rems(60.)),
            render: markdown_forge_margin,
        },
        Story {
            component: "Markdown",
            name: "markdown-forge-reading",
            size: size(rems(56.), rems(52.)),
            render: markdown_forge_reading,
        },
        Story {
            component: "Markdown",
            name: "markdown-hostile",
            size: size(rems(56.), rems(16.)),
            render: markdown_hostile,
        },
        Story {
            component: "Markdown",
            name: "markdown-dependabot",
            size: size(rems(56.), rems(88.)),
            render: markdown_dependabot,
        },
        Story {
            component: "Markdown",
            name: "markdown-html-comment",
            size: size(rems(56.), rems(64.)),
            render: markdown_html_comment,
        },
        Story {
            component: "Markdown",
            name: "markdown-html-table",
            size: size(rems(56.), rems(22.)),
            render: markdown_html_table,
        },
        Story {
            component: "Markdown",
            name: "markdown-table-margin",
            size: size(rems(30.), rems(44.)),
            render: markdown_table_margin,
        },
        Story {
            component: "Markdown",
            name: "markdown-images",
            size: size(rems(56.), rems(40.)),
            render: markdown_images,
        },
        Story {
            component: "Markdown",
            name: "markdown-images-margin",
            size: size(rems(30.), rems(26.)),
            render: markdown_images_margin,
        },
        Story {
            component: "Markdown",
            name: "markdown-images-not-shown",
            size: size(rems(56.), rems(36.)),
            render: markdown_images_not_shown,
        },
        Story {
            component: "Label",
            name: "labels",
            size: size(rems(24.), rems(9.)),
            render: labels,
        },
        Story {
            component: "Tag",
            name: "tag-variants",
            size: size(rems(40.), rems(3.)),
            render: tag_variants,
        },
        Story {
            component: "Tag",
            name: "tags-removable",
            size: size(rems(40.), rems(3.)),
            render: tags_removable,
        },
        Story {
            component: "Tag",
            name: "tag-sizes",
            size: size(rems(20.), rems(3.)),
            render: tag_sizes,
        },
        Story {
            component: "Badge",
            name: "badges",
            size: size(rems(14.), rems(3.5)),
            render: badges,
        },
        Story {
            component: "Avatar",
            name: "avatars",
            size: size(rems(14.), rems(4.5)),
            render: avatars,
        },
        Story {
            component: "AvatarGroup",
            name: "avatar-group",
            size: size(rems(14.), rems(3.)),
            render: avatar_group,
        },
        Story {
            component: "Separator",
            name: "separators",
            size: size(rems(24.), rems(9.5)),
            render: separators,
        },
        Story {
            component: "Skeleton",
            name: "skeleton",
            size: size(rems(24.), rems(4.)),
            render: skeleton,
        },
        Story {
            component: "Spinner",
            name: "spinners",
            size: size(rems(10.), rems(3.)),
            render: spinners,
        },
        Story {
            component: "Spinner",
            name: "spinners-moving",
            size: size(rems(10.), rems(3.)),
            render: spinners,
        },
        Story {
            component: "Progress",
            name: "progress",
            size: size(rems(24.), rems(6.)),
            render: progress,
        },
        Story {
            component: "Empty",
            name: "empty",
            size: size(rems(30.), rems(16.)),
            render: empty,
        },
        Story {
            component: "Empty",
            name: "empty-shortcuts",
            size: size(rems(30.), rems(22.)),
            render: empty_shortcuts,
        },
        Story {
            component: "Empty",
            name: "empty-shortcuts-narrow",
            size: size(rems(16.), rems(26.)),
            render: empty_shortcuts_narrow,
        },
        Story {
            component: "Alert",
            name: "alerts",
            size: size(rems(36.), rems(22.)),
            render: alerts,
        },
        Story {
            component: "DescriptionList",
            name: "description-lists",
            size: size(rems(36.), rems(17.)),
            render: description_lists,
        },
        // A column narrower than its values: a long branch and a long address wrap inside it.
        Story {
            component: "DescriptionList",
            name: "description-list-narrow",
            size: size(rems(28.), rems(14.)),
            render: description_list_narrow,
        },
    ]
}

/// Things side by side, centred on a line.
fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(Space::Sm)
}

/// Things one under the other.
fn column() -> Div {
    div().flex().flex_col().gap(Space::Md)
}

fn labels(_: &mut Window, _: &mut App) -> AnyElement {
    column()
        .gap(Space::Xs)
        .child(Label::new("A section title").font_weight(FontWeight::SEMIBOLD))
        .child(Label::new("Body text, the default"))
        .child(
            Label::new("Secondary text, muted")
                .typography(Typography::Sm)
                .muted(true),
        )
        .child(
            Label::new("A label above a field")
                .typography(Typography::Sm)
                .font_weight(FontWeight::MEDIUM),
        )
        .child(Label::code("acme/widget#42"))
        .into_any_element()
}

/// Tags the user can remove: a filter at each size, and one variant.
fn tags_removable(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(Space::Sm)
        .child(
            Tag::new("removable-sm", "State: open")
                .size(ControlSize::Sm)
                .on_remove("Remove the filter: state is open", |_, _, _| {}),
        )
        .child(Tag::new("removable-md", "Label: bug").on_remove("Remove the filter: label is bug", |_, _, _| {}))
        .child(
            Tag::new("removable-info", "Assigned to me")
                .variant(TagVariant::Info)
                .on_remove("Remove the filter: assigned to me", |_, _, _| {}),
        )
        .into_any_element()
}

fn tag_variants(_: &mut Window, _: &mut App) -> AnyElement {
    let variants = [
        (TagVariant::Primary, "Primary"),
        (TagVariant::Secondary, "Secondary"),
        (TagVariant::Outline, "Outline"),
        (TagVariant::Destructive, "Destructive"),
        (TagVariant::Success, "Success"),
        (TagVariant::Warning, "Warning"),
        (TagVariant::Info, "Info"),
    ];
    row()
        .children(variants.map(|(variant, label)| Tag::new(label, label).variant(variant)))
        .into_any_element()
}

fn tag_sizes(_: &mut Window, _: &mut App) -> AnyElement {
    let sizes = [
        (ControlSize::Sm, "sm"),
        (ControlSize::Md, "md"),
        (ControlSize::Lg, "lg"),
    ];
    row()
        .children(sizes.map(|(size, name)| Tag::new(name, "bug").size(size)))
        .into_any_element()
}

fn badges(_: &mut Window, _: &mut App) -> AnyElement {
    row()
        .gap(Space::Lg)
        .child(Badge::count("count", 3, "3 unread").child(Button::icon("inbox", IconName::Inbox, "Inbox")))
        .child(Badge::count("many", 120, "120 unread").child(Button::icon("bell", IconName::Bell, "Notifications")))
        .child(Badge::dot("dot", "New activity").child(Button::icon("settings", IconName::Settings, "Settings")))
        .into_any_element()
}

fn avatars(_: &mut Window, _: &mut App) -> AnyElement {
    let sizes = [
        (ControlSize::Sm, "sm"),
        (ControlSize::Md, "md"),
        (ControlSize::Lg, "lg"),
    ];
    row()
        .children(sizes.map(|(size, name)| Avatar::new(name, "Ada Lovelace").size(size)))
        .child(Avatar::new("other", "Grace Hopper"))
        .into_any_element()
}

fn avatar_group(_: &mut Window, _: &mut App) -> AnyElement {
    let names = [
        "Ada Lovelace",
        "Grace Hopper",
        "Alan Turing",
        "Edsger Dijkstra",
        "Barbara Liskov",
    ];
    names
        .into_iter()
        .fold(AvatarGroup::new("reviewers", "Reviewers"), |group, name| {
            group.child(Avatar::new(name, name))
        })
        .into_any_element()
}

fn separators(_: &mut Window, _: &mut App) -> AnyElement {
    column()
        .child(Label::new("Above"))
        .child(Separator::horizontal())
        .child(Separator::horizontal().label("or"))
        .child(
            row()
                .h(Space::Xl)
                .child(Label::new("Left"))
                .child(Separator::vertical())
                .child(Label::new("Right")),
        )
        .into_any_element()
}

fn skeleton(_: &mut Window, _: &mut App) -> AnyElement {
    row()
        .items_start()
        .gap(Space::Md)
        .child(div().size(Space::Xxl).flex_shrink_0().child(Skeleton::block()))
        .child(
            column()
                .flex_1()
                .gap(Space::Sm)
                .child(Skeleton::text(Typography::Md))
                .child(div().w_1_2().child(Skeleton::text(Typography::Sm))),
        )
        .into_any_element()
}

fn spinners(_: &mut Window, _: &mut App) -> AnyElement {
    let sizes = [
        (ControlSize::Sm, "sm"),
        (ControlSize::Md, "md"),
        (ControlSize::Lg, "lg"),
    ];
    row()
        .gap(Space::Md)
        .children(sizes.map(|(size, name)| Spinner::new(name, "Syncing").size(size)))
        .into_any_element()
}

fn progress(_: &mut Window, _: &mut App) -> AnyElement {
    column()
        .child(Progress::new("none", "Downloading").value(0.))
        .child(Progress::new("some", "Downloading").value(40.))
        .child(Progress::new("all", "Downloading").value(100.))
        .child(Progress::new("warning", "Context used").value(90.).warning(true))
        .into_any_element()
}

fn empty(_: &mut Window, _: &mut App) -> AnyElement {
    Empty::new("empty", IconName::Inbox, "Nothing needs you")
        .description("New notifications show up here as they arrive.")
        .action(Button::new("refresh", "Refresh").leading_icon(IconName::RefreshCw))
        .into_any_element()
}

/// Nothing open in the main area: what to do, and the main shortcuts.
fn empty_shortcuts(_: &mut Window, _: &mut App) -> AnyElement {
    let keys = |key: &'static str| gpui_kit::Keystroke::parse(key).expect("a valid keystroke");
    Empty::new("nothing-open", IconName::Inbox, "Nothing open")
        .description("Open an item from the inbox or a view, or start a session.")
        .action(Button::new("new-session", "New session").leading_icon(IconName::MessageSquarePlus))
        .shortcut("Inbox", keys("ctrl-1"))
        .shortcut("Agents", keys("ctrl-2"))
        .shortcut("Settings", keys("ctrl-,"))
        .into_any_element()
}

/// A narrow pane: a long label wraps, flush left, its keys beside it.
fn empty_shortcuts_narrow(_: &mut Window, _: &mut App) -> AnyElement {
    let keys = |key: &'static str| gpui_kit::Keystroke::parse(key).expect("a valid keystroke");
    Empty::new("nothing-open-narrow", IconName::Inbox, "Nothing open")
        .description("Open an item, or start a session.")
        .shortcut("Inbox", keys("ctrl-1"))
        .shortcut("Open the most recent review session", keys("ctrl-shift-r"))
        .shortcut("Settings", keys("ctrl-,"))
        .into_any_element()
}

fn alerts(_: &mut Window, _: &mut App) -> AnyElement {
    column()
        .child(Alert::new(
            "info",
            AlertVariant::Info,
            "Syncing runs every five minutes.",
        ))
        .child(Alert::new(
            "success",
            AlertVariant::Success,
            "All feeds are up to date.",
        ))
        .child(
            Alert::new("warning", AlertVariant::Warning, "The GitHub token expires in 3 days.")
                .title("Token expiring")
                .on_close("Dismiss", |_, _, _| {}),
        )
        .child(Alert::new("destructive", AlertVariant::Destructive, "Jira refused the token.").title("Sync failed"))
        .child(Alert::new("banner", AlertVariant::Info, "A new version is ready.").banner(true))
        .into_any_element()
}

fn description_lists(_: &mut Window, _: &mut App) -> AnyElement {
    column()
        .child(
            DescriptionList::new("facts", "Details")
                .item("Repository", "acme/widget")
                .item("Author", "Ada Lovelace")
                .item("Updated", "2 hours ago"),
        )
        .child(
            div().w(Width::ListPane).child(
                DescriptionList::new("facts-grid", "Details")
                    .vertical(true)
                    .bordered(true)
                    .columns(2)
                    .item("Status", "In review")
                    .item("Priority", "High")
                    .item("Sprint", "Sprint 12")
                    .item("Points", "3"),
            ),
        )
        .into_any_element()
}

/// Details 360 pixels wide (a hover card's width), narrower than a view's preview margin: a
/// branch and an address longer than the value column wrap inside it, breaking inside a word
/// where they must; a short value stays on one line.
fn description_list_narrow(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(Width::HoverCard)
        .child(
            DescriptionList::new("narrow-facts", "Details")
                .item(
                    "Branch",
                    "dependabot/npm_and_yarn/packages/renderer/containers-engine-bindings-12.3.4",
                )
                .item("Link", "https://github.com/podman-desktop/podman-desktop/pull/20501")
                .item("State", "Open"),
        )
        .into_any_element()
}

/// A description of `acme/widget#42`: what Markdown shows, and the items it names.
const DESCRIPTION: &str = "\
### Read notifications through a cache

Follows #40, which reads them in pages, and fixes #7: after a restart the reader no longer \
reads every notification twice. The release waits for acme/infra!88 (KEY-1288).

- **Cache**: one per account, emptied on sign-out
- A bare link to an item becomes the item: https://gitlab.com/acme/infra/-/merge_requests/103
- A link with words keeps them: [the design](https://example.com/design)

```rust
// Code keeps its text: #42 stays #42 here.
let cache = Cache::new(account);
```

> Text in `#7` code, or escaped as \\#7, is not a reference.
";

fn markdown(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    Markdown::new("markdown", DESCRIPTION)
        .home(super::live::key("acme/widget#42"))
        .into_any_element()
}

/// Links to items, and to places in them, wherever a text has them.
const LINKED: &str = "\
### After https://github.com/acme/widget/pull/40#pullrequestreview-3920174455

The cache is agreed in https://github.com/acme/widget/pull/42#issuecomment-8011390040, not in \
<https://github.com/acme/widget/pull/42#issuecomment-8011402217>. **Before \
https://gitlab.com/acme/infra/-/merge_requests/88#note_2741093356**, read #7 again.

- The reader: https://github.com/acme/widget/pull/42/changes#diff-ee9a522875130ee9
- Its tests: https://github.com/acme/widget/pull/42/changes/809ed391ac23c075a585.
- A link with words keeps them: [the thread](https://github.com/acme/widget/pull/42#discussion_r4855242152)

| Asked by | Where |
|---|---|
| Ada | https://github.com/acme/widget/pull/42#discussion_r4855242152 |
| Grace | https://issues.example.com/browse/KEY-1288?focusedCommentId=16543210 |

> Nobody knows https://example.com/acme/other/pull/3#issuecomment-1 here.
";

fn markdown_links(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    Markdown::new("markdown-links", LINKED)
        .home(super::live::key("acme/widget#42"))
        .into_any_element()
}

/// The same in a page's margin.
fn markdown_links_margin(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Margin)
        .child(Markdown::new("markdown-links-margin", LINKED).home(super::live::key("acme/widget#42")))
        .into_any_element()
}

/// A forge's issue as its author wrote it: an excerpt of a public issue, zed-industries/zed#30500
/// (the settings it pasted cut short), with its raw HTML, its images and its code.
const FORGE_ISSUE: &str = r#"### Summary

### Pressing colon `:` types a dot `.` in the command palette

**Expected Behavior**: Empty bar
**Actual Behavior**: A dot is typed automatically in the bar

<details><summary>click to expand</summary>

```json
{
  "base_keymap": "VSCode",
  "vim_mode": true,
  "cursor_blink": false
}
```
</details>

![Image](https://github.com/user-attachments/assets/b0ff244f-52ba-460b-8c9c-9f3a649f2090)

**UPDATE**: *Another symptom*: using numbers for navigation in vim mode ignores numbers (example: `20j` moves only one line downwards) and so is the case with other actions that involve numbers like pressing `0` to move to the beginning of the line.

![Image](https://github.com/user-attachments/assets/641f04f5-8b6e-41f0-bc5b-3e4f4fc8b0c7)

### Zed Version and System Specs

```
Zed: v0.185.15 (Zed)
OS: Linux Wayland arch unknown
Memory: 38.8 GiB
Architecture: x86_64
```
"#;

/// What anyone can write in a description, to make a reader's app run or fetch something.
const HOSTILE: &str = r"# A heading that shouts over the page

- [a script link](javascript:alert(1)), [a data link](data:text/html;base64,PHNjcmlwdD4=), [a file](file:///etc/passwd)
- <https://example.com/autolink> and https://example.com/bare stay links
  - nested, ![tracking pixel](https://example.com/pixel.gif)
    - deeper, ![inline svg](data:image/svg+xml;base64,PHN2Zz4=)

<img src=x onerror=alert(1)> <script>alert(1)</script>

[![build](https://ci.example.com/badge.svg)](https://ci.example.com)
";

fn markdown_forge_margin(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Margin)
        .child(Markdown::new("forge-margin", FORGE_ISSUE))
        .into_any_element()
}

fn markdown_forge_reading(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Reading)
        .child(Markdown::new("forge-reading", FORGE_ISSUE))
        .into_any_element()
}

fn markdown_hostile(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Reading)
        .child(Markdown::new("hostile", HOSTILE))
        .into_any_element()
}

/// The body of a Dependabot pull request (podman-desktop/extension-podman-quadlet#2017): its
/// release notes and commits in two folds, written in HTML.
const DEPENDABOT: &str = include_str!("data/dependabot-quadlet-2017.md");

/// A Dependabot description: both folds closed, then both open.
fn markdown_dependabot(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let open = DEPENDABOT.replace("<details>", "<details open>");
    div()
        .w(Width::Reading)
        .flex()
        .flex_col()
        .gap(Space::Lg)
        .child(Markdown::new("dependabot-closed", DEPENDABOT))
        .child(Separator::horizontal())
        .child(Markdown::new("dependabot-open", open))
        .into_any_element()
}

/// tokio-rs/tokio#8871's description: the pull request template's note to its author, an HTML
/// comment, first.
const TOKIO_8871: &str = include_str!("data/tokio-8871.md");

/// A description that starts with its template's HTML comment: the comment is not shown.
fn markdown_html_comment(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Reading)
        .child(Markdown::new("html-comment", TOKIO_8871))
        .into_any_element()
}

/// A GitLab bot's comment on a merge request (a pipeline's task statuses): a rule and a table
/// written in HTML, each task's link written in Markdown inside its cell. The failed task's ❌ is
/// left out: the bundled emoji font has no glyph for it, and a fallback differs between machines
/// (#922).
const GITLAB_PIPELINE_TASKS: &str = include_str!("data/gitlab-pipeline-tasks.md");

/// The pipeline's task statuses, a rule and a table, in a reading column.
fn markdown_html_table(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Reading)
        .child(Markdown::new("html-table", GITLAB_PIPELINE_TASKS))
        .into_any_element()
}

/// Tables wider than a margin: they stay inside it, their cells wrapping.
const WIDE_TABLE: &str = "\
| Check | Runner | Result |
|---|---|---|
| `cargo clippy --workspace --all-targets --all-features` | ubuntu-24.04-x86_64-large | Passed after 4 minutes |
| `cargo test --workspace` | ubuntu-24.04-x86_64-large | Failed: 2 of 1,204 tests |

---

Written in Markdown above the rule, in HTML below it.
";

/// The pipeline's task statuses and a wide Markdown table, in a margin.
fn markdown_table_margin(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Margin)
        .flex()
        .flex_col()
        .gap(Space::Lg)
        .child(Markdown::new("wide-table", WIDE_TABLE))
        .child(Markdown::new("margin-table", GITLAB_PIPELINE_TASKS))
        .into_any_element()
}

/// The images of the stories: the sample screenshot (192 × 128), decoded once; an address
/// ending in `loading` loads for ever, one in `missing` or `too-large` fails, one in `elsewhere`
/// waits to be asked for. Nothing is fetched.
#[derive(Default)]
struct SampleImages {
    shot: std::sync::Mutex<Option<std::sync::Arc<gpui_kit::RenderImage>>>,
}

impl crate::ImageLoader for SampleImages {
    fn image(&self, url: &gpui_kit::SharedUri, _: &mut Window, _: &mut App) -> crate::ImageLoad {
        if url.ends_with("loading") {
            return crate::ImageLoad::Loading("Loading image".into());
        }
        if url.ends_with("missing") {
            return crate::ImageLoad::Failed("Couldn't load".into());
        }
        if url.ends_with("too-large") {
            return crate::ImageLoad::Failed("Too large to show".into());
        }
        if url.ends_with("elsewhere") {
            return crate::ImageLoad::Waiting("On another site: click to load".into());
        }
        crate::ImageLoad::Ready(gpui_kit::size(192.into(), 128.into()))
    }

    fn pixels(
        &self,
        _: &gpui_kit::SharedUri,
        _: gpui_kit::Size<gpui_kit::DevicePixels>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<std::sync::Arc<gpui_kit::RenderImage>> {
        let mut shot = self.shot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let image = shot.get_or_insert_with(|| {
            gpui_kit::Image::from_bytes(
                gpui_kit::ImageFormat::Png,
                include_bytes!("../../assets/samples/screenshot.png").to_vec(),
            )
            .to_image_data(cx.svg_renderer())
            .expect("the sample screenshot")
        });
        Some(image.clone())
    }

    fn open(&self, _: &gpui_kit::SharedUri, _: usize, _: &mut Window, _: &mut App) {}
}

/// Images as a forge's text holds them: an attachment written in HTML with its width, one in
/// Markdown alone on its line, a badge among words, one still loading in the room its author
/// gave, and, among words, one still loading and one that can't be had: their alt links.
const IMAGES: &str = r#"The search field's clear button overflows the panel at 125% scaling:

<img width="288" alt="The clear button past the panel's edge" src="https://github.com/user-attachments/assets/clear-button" />

The same panel at 100%, where it fits, and the build ![build passing](https://ci.example.com/badge.svg) as a badge among the words:
![The panel at 100%](https://github.com/user-attachments/assets/panel-100)

<img width="240" height="96" alt="The panel at 150%, loading" src="https://github.com/user-attachments/assets/loading" />

![A recording of the overflow, loading](https://github.com/user-attachments/assets/recording-loading) and ![A recording that can't be had](https://github.com/user-attachments/assets/missing)
"#;

/// Images that don't show, and why: alone, with and without alt text, in the room their author
/// gave, in a table's cells and among words; one waiting to be asked for.
const IMAGES_NOT_SHOWN: &str = r#"![The panel at 200%](https://github.com/user-attachments/assets/too-large)

![](https://github.com/user-attachments/assets/missing)

<img width="288" height="120" alt="The clear button past the panel's edge" src="https://github.com/user-attachments/assets/missing" />

![A chart of the build times](https://example.com/elsewhere)

| | Light | Dark |
|---|---|---|
| Before | ![](https://github.com/user-attachments/assets/panel-100) | ![](https://github.com/user-attachments/assets/loading) |
| After | ![](https://github.com/user-attachments/assets/too-large) | ![The panel, dark](https://github.com/user-attachments/assets/missing) |

Same here ![a recording of the overflow](https://github.com/user-attachments/assets/missing) and ![the build](https://example.com/elsewhere) among words.
"#;

/// Images that don't show, in a reading column.
fn markdown_images_not_shown(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Reading)
        .child(Markdown::new("images", IMAGES_NOT_SHOWN).images(std::sync::Arc::new(SampleImages::default())))
        .into_any_element()
}

/// A text's images in their states, in a reading column.
fn markdown_images(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Reading)
        .child(Markdown::new("images", IMAGES).images(std::sync::Arc::new(SampleImages::default())))
        .into_any_element()
}

/// An attachment as GitHub writes it, far wider than the margin (#908's own): it fits the
/// margin, its aspect kept.
const WIDE_IMAGE: &str = r#"Today an HTML image shows as raw text:

<img width="1263" height="544" alt="An image tag shown as its text" src="https://github.com/user-attachments/assets/70356783-b055-466b-9ba7-3d0d759e6758" />

And a Markdown image as its alt link."#;

/// A wide image in a margin.
fn markdown_images_margin(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .w(Width::Margin)
        .child(Markdown::new("images-margin", WIDE_IMAGE).images(std::sync::Arc::new(SampleImages::default())))
        .into_any_element()
}

const READER_OLD: &str =
    "pub fn read(account: &Account) -> Vec<Notification> {\n    let page = fetch(account, 1);\n    page.items\n}\n";
const READER_NEW: &str = "pub fn read(account: &Account, cache: &Cache) -> Vec<Notification> {\n    cache.get_or(account, || {\n        let page = fetch(account, 1);\n        page.items\n    })\n}\n";

/// A change to a file, in one column and side by side.
fn diff(window: &mut Window, cx: &mut App) -> AnyElement {
    let patch = crate::unified_patch("crates/reader/src/lib.rs", READER_OLD, READER_NEW);
    let (unified_rows, split_rows) = (crate::patch_rows(&patch, false), crate::patch_rows(&patch, true));
    let unified = window.use_keyed_state("diff-unified", cx, |_, cx| {
        gpui_kit::component::diff::DiffState::new(
            gpui_kit::component::diff::DiffFile::parse(&patch).unwrap_or_default(),
            cx,
        )
    });
    let patch = crate::unified_patch("crates/reader/src/lib.rs", READER_OLD, READER_NEW);
    let split = window.use_keyed_state("diff-split", cx, |_, cx| {
        gpui_kit::component::diff::DiffState::new(
            gpui_kit::component::diff::DiffFile::parse(&patch).unwrap_or_default(),
            cx,
        )
    });
    column()
        .child(crate::Diff::new("unified", &unified).lines(unified_rows))
        .child(crate::Diff::new("split", &split).split(true).lines(split_rows))
        .into_any_element()
}

/// Each file of tokio-rs/tokio#8870 in its own diff, one under the other in a column that
/// scrolls, as a review shows them; `mod.rs`'s patch cut at a size limit, its hunk shorter than
/// its header says. Every one paints its lines (#380).
fn diff_column(window: &mut Window, cx: &mut App) -> AnyElement {
    let mut files = super::review_diff::PATCH
        .split_inclusive('\n')
        .fold(Vec::<String>::new(), |mut files, line| {
            match files.last_mut() {
                Some(file) if !line.starts_with("diff --git") => file.push_str(line),
                _ => files.push(line.to_owned()),
            }
            files
        });
    if let Some(cut) = files.get_mut(1) {
        *cut = cut.split_inclusive('\n').take(9).collect();
    }
    let diffs = files.into_iter().enumerate().map(|(index, file)| {
        let state = window.use_keyed_state(("diff-column", index), cx, |_, cx| {
            gpui_kit::component::diff::DiffState::new(crate::display::parse_patch(&file), cx)
        });
        crate::Diff::new(("diff-column-file", index), &state)
            .lines(crate::patch_rows(&file, false))
            .flex_shrink_0()
    });
    div()
        .id("diff-column")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .children(diffs)
        .into_any_element()
}

/// Where a new session runs: a scratch folder, a new worktree, a repository to clone, a search
/// that found nothing.
fn icons_workplace(_: &mut Window, _: &mut App) -> AnyElement {
    let icon = |icon, text: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(Space::Xs)
            .child(Icon::new(icon))
            .child(Label::new(text))
    };
    div()
        .flex()
        .items_center()
        .gap(Space::Lg)
        .child(icon(IconName::Folder, "Scratch folder"))
        .child(icon(IconName::GitBranchPlus, "New worktree"))
        .child(icon(IconName::Download, "Clone"))
        .child(icon(IconName::Search, "No match"))
        .into_any_element()
}

/// Icons on their own: each tone at each size, then as rows and messages use them.
fn icons(_: &mut Window, _: &mut App) -> AnyElement {
    let tones = [
        IconTone::Default,
        IconTone::Muted,
        IconTone::Primary,
        IconTone::Success,
        IconTone::Warning,
        IconTone::Danger,
        IconTone::Info,
    ];
    let row = |size: IconSize| {
        tones
            .iter()
            .fold(div().flex().items_center().gap(Space::Md), |row, tone| {
                row.child(Icon::new(IconName::CircleAlert).size(size).tone(*tone))
            })
    };
    column()
        .gap(Space::Md)
        .child(row(IconSize::Sm))
        .child(row(IconSize::Md))
        .child(row(IconSize::Lg))
        .child(
            div()
                .flex()
                .items_center()
                .gap(Space::Sm)
                .child(
                    Icon::new(IconName::Info)
                        .tone(IconTone::Danger)
                        .label("icons-problem", "Problem"),
                )
                .child(Label::new("The token expired on 2 December").id("icons-problem-text")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(Space::Sm)
                .child(Icon::new(IconName::Inbox).tone(IconTone::Muted))
                .child(Label::new("GitHub notifications").id("icons-feed"))
                .child(Label::secondary("every 2 min").id("icons-feed-meta")),
        )
        .into_any_element()
}

/// Counts of lines added and removed: both, one, none, with where they are, and small.
fn change_counts(_: &mut Window, _: &mut App) -> AnyElement {
    column()
        .child(
            ChangeCounts::new("counts-files", 145, 26)
                .label("145 additions, 26 deletions, in 5 files")
                .files("in 5 files"),
        )
        .child(ChangeCounts::new("counts-added", 3, 0).label("3 additions"))
        .child(ChangeCounts::new("counts-removed", 0, 8).label("8 deletions"))
        .child(ChangeCounts::new("counts-none", 0, 0).label("No changes"))
        .child(
            ChangeCounts::new("counts-small", 1204, 377)
                .label("1204 additions, 377 deletions, in 31 files")
                .files("in 31 files")
                .typography(Typography::Sm),
        )
        .into_any_element()
}

/// Changes counted, one shown.
fn diff_stats(_: &mut Window, _: &mut App) -> AnyElement {
    column()
        .child(
            crate::DiffStat::new("reader", "lib.rs", READER_OLD, READER_NEW)
                .patch(crate::unified_patch("crates/reader/src/lib.rs", READER_OLD, READER_NEW))
                .default_open(true),
        )
        .child(crate::DiffStat::new("cache", "cache.rs", "", "pub struct Cache;\n"))
        .into_any_element()
}
