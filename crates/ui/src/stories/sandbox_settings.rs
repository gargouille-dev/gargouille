//! Mockups: the settings page where a user sets up sandboxes for their sessions (#1185).
//!
//! A section of the settings beside the agents: the templates, and under them where sandboxes run.
//! A template is a form over the settings, as an AI provider is; the same form as a page of the
//! tree, as an agent has, is the other variant (`sandbox-template-page`). A template's image is
//! tested by making a sandbox from it: that is the only way to know what it holds.
//!
//! Nothing here is wired; what the catalogue lacks is composed here.

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, FontWeight, SharedString, Window, div, rems, size,
};

use super::Story;
use super::fake::{column, tool};
use crate::tokens::{ControlSize, Radius, Space, Tone, Typography, TypographyExt as _, Width};
use crate::{
    Button, ButtonVariant, Collapsible, Cut, Dialog, DropdownMenu, Field, FieldRow, FormSection, FoundPage, FoundState,
    IconName, IndexPath, Input, InputState, Item, ItemGroup, ItemSize, KeyValueList, KeyValueRow, Label, LargeDialog,
    Menu, MenuItem, RadioGroup, SearchableVec, Select, SelectState, Separator, Spinner, Switch, Textarea,
    TextareaState, Tree, TreeRow, TreeState, open_dialog, open_large_dialog,
};

/// The words the access levels are said in, decided in #1185.
const READ_ONLY: (&str, &str) = ("Read-only", "The agent can clone and fetch. You push from Gargouille.");
const READ_WRITE: (&str, &str) = (
    "Read and write",
    "The agent can also push and open pull requests. It can push to any branch your forge doesn't protect.",
);

/// The template the stories edit.
const RUST: &str = "Rust, 8 GB";
const RUST_IMAGE: &str = "registry.example.com/agents/rust:1.90";
/// The gateway's name when it runs here: "This computer" alone is a session outside any sandbox.
const LOCAL: &str = "OpenShell on this computer";
const SHARED: &str = "sandboxes.example.com";

pub(super) fn stories() -> Vec<Story> {
    let story = |name, render| Story {
        component: "Mockup",
        name,
        // The user's window: 1707 by 960 px, in rems at the base.
        size: size(rems(1707. / 14.), rems(960. / 14.)),
        render,
    };
    vec![
        story("sandbox-settings", |w, cx| settings(Page::Ready, None, w, cx)),
        story("sandbox-settings-first", |w, cx| settings(Page::First, None, w, cx)),
        story("sandbox-settings-no-gateway", |w, cx| {
            settings(Page::NoGateway, None, w, cx)
        }),
        story("sandbox-settings-unreachable", |w, cx| {
            settings(Page::Unreachable, None, w, cx)
        }),
        story("sandbox-settings-not-allowed", |w, cx| {
            settings(Page::NotAllowed, None, w, cx)
        }),
        story("sandbox-template-new", |w, cx| {
            settings(Page::First, Some(Form::New), w, cx)
        }),
        story("sandbox-template-edit", |w, cx| {
            settings(Page::Ready, Some(Form::Edit), w, cx)
        }),
        story("sandbox-template-page", |w, cx| settings(Page::Template, None, w, cx)),
        Story {
            size: size(rems(1120. / 14.), rems(330. / 14.)),
            ..story("sandbox-template-test", test_states)
        },
        Story {
            size: size(rems(576. / 14.), rems(490. / 14.)),
            ..story("sandbox-template-advanced", advanced_open)
        },
        Story {
            // The smallest window the app has.
            size: size(rems(848. / 14.), rems(480. / 14.)),
            ..story("sandbox-template-small-window", |w, cx| {
                settings(Page::Ready, Some(Form::Edit), w, cx)
            })
        },
    ]
}

/// What the settings show.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    /// Templates, and their gateway answering.
    Ready,
    /// No template yet, a gateway found on this computer.
    First,
    /// No template, and no gateway.
    NoGateway,
    /// Templates, their gateway not answering.
    Unreachable,
    /// Two gateways, the shared one not letting the user do what a session needs.
    NotAllowed,
    /// The other variant: a template as a page of its own.
    Template,
}

/// The form open over them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// A new template: all filled in but its name.
    New,
    /// One edited, its image just tested.
    Edit,
}

/// What the last test of an image found.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Test {
    NotRun,
    Running,
    Passed,
    NotFound,
    NoAgent,
}

/// The settings over the window, then `form` over them.
fn settings(page: Page, form: Option<Form>, window: &mut Window, cx: &mut App) -> AnyElement {
    window.use_keyed_state("settings-opened", cx, |window, cx| {
        window.defer(cx, move |window, cx| {
            let view = cx.new(|cx| Settings::new(page, window, cx));
            let focus = view.read(cx).focus.clone();
            open_large_dialog(
                window,
                cx,
                LargeDialog::new("Settings", "Close", view).initial_focus(&focus),
            );
            if let Some(form) = form {
                open_form(form, window, cx);
            }
        });
    });
    super::views::a_list(window, cx)
}

/// The settings dialog as the app lays it out: the search over the tree of pages, a divider, the
/// page under its name.
struct Settings {
    page: Page,
    focus: FocusHandle,
    search: Entity<InputState>,
    tree: Entity<TreeState>,
    found: Entity<FoundState>,
    fields: Entity<Fields>,
}

impl Settings {
    fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = |cx: &mut App| {
            let sandboxes = TreeRow::new("sandboxes", "Sandboxes");
            let sandboxes = match page {
                Page::Unreachable | Page::NotAllowed => sandboxes.mark("A gateway needs you"),
                Page::Template => sandboxes.children([
                    TreeRow::new("sandboxes/rust", RUST),
                    TreeRow::new("sandboxes/web", "Web"),
                    TreeRow::new("sandboxes/services", "Integration tests and their services"),
                ]),
                _ => sandboxes,
            };
            TreeState::new(
                [
                    TreeRow::new("connections", "Connections").children([
                        TreeRow::new("github", "github.com"),
                        TreeRow::new("gitlab", "gitlab.example.com"),
                    ]),
                    TreeRow::new("providers", "AI providers"),
                    TreeRow::new("agents", "Agents").children([
                        TreeRow::new("agents/claude", "Claude"),
                        TreeRow::new("agents/codex", "Codex"),
                        TreeRow::new("agents/opencode", "OpenCode"),
                    ]),
                    sandboxes,
                    TreeRow::new("appearance", "Appearance"),
                    TreeRow::new("notifications", "Notifications"),
                ],
                cx,
            )
        };
        let chosen = if page == Page::Template {
            "sandboxes/rust"
        } else {
            "sandboxes"
        };
        Self {
            page,
            focus: cx.focus_handle(),
            search: cx.new(|cx| InputState::new(window, cx).placeholder("Search settings")),
            tree: cx.new(|cx| {
                let mut tree = tree(cx);
                tree.choose(chosen, cx);
                tree
            }),
            found: cx.new(|_| FoundState::new()),
            fields: cx.new(|cx| Fields::new(Form::Edit, window, cx)),
        }
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, sections) = match self.page {
            Page::Template => (RUST, template_page(self.fields.read(cx), cx)),
            Page::NoGateway => ("Sandboxes", vec![no_gateway()]),
            page => ("Sandboxes", vec![templates(page, cx), gateways(page, cx)]),
        };
        div()
            .size_full()
            .flex()
            .track_focus(&self.focus)
            .child(
                column()
                    .w(Width::Dock)
                    .min_w(Width::Sidebar)
                    .h_full()
                    .gap(Space::Sm)
                    .p(Space::Sm)
                    .child(div().flex_none().child(
                        Input::new("settings-search", &self.search, "Search settings").leading_icon(IconName::Search),
                    ))
                    .child(Tree::new("settings-tree", "Settings", &self.tree)),
            )
            .child(Separator::vertical().id("settings-divider"))
            .child(
                column()
                    .flex_auto()
                    .w(Width::Dialog)
                    .h_full()
                    .child(
                        div().flex_none().px(Space::Xl).pt(Space::Lg).child(
                            Label::new(name)
                                .typography(Typography::Lg)
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate(),
                        ),
                    )
                    .child(
                        column().flex_1().child(
                            FoundPage::new("sandboxes-page", name, &self.found).size_full().child(
                                column()
                                    .flex_shrink_0()
                                    .w_full()
                                    .max_w(Width::Page)
                                    .px(Space::Xl)
                                    .py(Space::Lg)
                                    .gap(Space::Xl)
                                    .children(sections),
                            ),
                        ),
                    ),
            )
    }
}

// The page.

/// Rows on one muted surface, as every page of the settings groups them.
fn surface(rows: ItemGroup, cx: &App) -> Div {
    div()
        .rounded(Radius::Lg.get(cx))
        .bg(cx.theme().muted)
        .p(Space::Xxs)
        .child(rows)
}

fn eid(a: &str, b: &str) -> ElementId {
    ElementId::Name(format!("{a}-{b}").into())
}

/// An icon and a short line after it, both in `tone`.
fn said(id: &'static str, icon: IconName, tone: Tone, text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex()
        .gap(Space::Xs)
        .child(
            div()
                .flex_none()
                .h(Typography::Sm.line_height())
                .flex()
                .items_center()
                .child(Icon::new(icon).size(Space::Md).text_color(tone.color(cx))),
        )
        .child(
            Label::new(text)
                .id(id)
                .min_w_0()
                .typography(Typography::Sm)
                .when(tone == Tone::Danger, |label| label.text_color(tone.color(cx))),
        )
}

/// A template, as its row says it.
struct Template {
    id: &'static str,
    name: &'static str,
    /// What the last test found, its size, where it runs when there are two places.
    about: &'static str,
    /// Cut in its middle: its start and its end tell two images apart.
    image: &'static str,
    access: &'static str,
}

fn template_menu(_: &mut Window, _: &mut App) -> Menu {
    Menu::new()
        .item(MenuItem::new("Test"))
        .item(MenuItem::new("Edit…"))
        .item(MenuItem::new("Duplicate…"))
        .item(MenuItem::new("Make default"))
        .separator()
        .item(MenuItem::new("Remove…").destructive())
}

/// A template's row; a click edits it.
fn template_row(template: &Template) -> Item {
    let id = template.id;
    Item::new(id)
        .size(ItemSize::Sm)
        .media(IconName::Box)
        .title(template.name)
        .description_element(
            div()
                .flex()
                .min_w_0()
                .gap(Space::Xs)
                .child(
                    Label::secondary(format!("{} ·", template.about))
                        .id(eid(id, "about"))
                        .flex_none(),
                )
                .child(Cut::Middle.apply(Label::secondary(template.image).id(eid(id, "image")))),
        )
        .action(Label::secondary(template.access).id(eid(id, "access")))
        .action(DropdownMenu::new(
            tool("template-more", IconName::Ellipsis, "More"),
            template_menu,
        ))
        .on_click(|_, _, _| {})
        .context_menu(template_menu)
}

/// The templates: what each holds, its size and its image, its access to the repository.
fn templates(page: Page, cx: &App) -> AnyElement {
    let add = Button::new("add-template", "New template…").leading_icon(IconName::Plus);
    let section = FormSection::new("templates-section", "Templates");
    if page == Page::First {
        return section
            .child(
                column()
                    .gap(Space::Md)
                    .child(
                        Label::secondary(
                            "None yet. In a sandbox, an agent works on its own clone, away from your files, and \
                             reaches only the network you allow.",
                        )
                        .id("templates-none"),
                    )
                    .child(div().flex().child(add.variant(ButtonVariant::Primary))),
            )
            .into_any_element();
    }
    let two = page == Page::NotAllowed;
    let rows = [
        Template {
            id: "rust",
            name: RUST,
            about: if two {
                "On this computer · Claude, Gemini CLI, OpenCode · 4 CPUs, 8 GB"
            } else {
                "Claude, Gemini CLI, OpenCode · 4 CPUs, 8 GB"
            },
            image: RUST_IMAGE,
            access: if page == Page::Unreachable {
                "Can't start"
            } else {
                "Read-only"
            },
        },
        Template {
            id: "web",
            name: "Web",
            about: if two {
                "On sandboxes.example.com · Claude, Codex · 2 CPUs, 4 GB"
            } else {
                "Claude, Codex · 2 CPUs, 4 GB"
            },
            image: "Gargouille's image",
            access: if page == Page::Ready {
                "Read and write"
            } else {
                "Can't start"
            },
        },
        Template {
            id: "services",
            name: "Integration tests and their services",
            about: if two {
                "On sandboxes.example.com · Not tested · 8 CPUs, 16 GB"
            } else {
                "Not tested · 8 CPUs, 16 GB"
            },
            image: "registry.example.com/platform-engineering/continuous-integration/postgres-redis-kafka-toolchain:2026.12",
            access: if page == Page::Ready {
                "Read-only"
            } else {
                "Can't start"
            },
        },
    ];
    let rows = rows
        .into_iter()
        .fold(ItemGroup::new("templates", "Templates"), |group, template| {
            group.item(template_row(&template))
        });
    section
        .child(
            column()
                .gap(Space::Md)
                .child(surface(rows, cx))
                .child(div().flex().child(add)),
        )
        .into_any_element()
}

fn gateway_menu(_: &mut Window, _: &mut App) -> Menu {
    Menu::new()
        .item(MenuItem::new("Check again"))
        .separator()
        .item(MenuItem::new("Remove…").destructive())
}

/// Where sandboxes run: each gateway, whether it answers, its version, or what is wrong with it.
fn gateways(page: Page, cx: &App) -> AnyElement {
    let row = |id: &'static str, name: &'static str| {
        Item::new(id)
            .size(ItemSize::Sm)
            .media(IconName::Server)
            .title(name)
            .context_menu(gateway_menu)
    };
    let more = || DropdownMenu::new(tool("gateway-more", IconName::Ellipsis, "More"), gateway_menu);
    let again = |id| Button::new(id, "Check again").size(ControlSize::Sm);
    let local = row("gateway-local", LOCAL);
    let local = if page == Page::Unreachable {
        local
            .description_element(said(
                "gateway-local-problem",
                IconName::CircleAlert,
                Tone::Danger,
                "127.0.0.1:8080 doesn't answer, so no sandbox can start. Is OpenShell running?",
                cx,
            ))
            .action(again("gateway-local-again"))
    } else {
        local
            .description("Version 0.1.14 · 127.0.0.1:8080")
            .action(Label::secondary("Connected").id("gateway-local-state"))
    };
    let rows = ItemGroup::new("gateways", "Where sandboxes run").item(local.action(more()));
    let rows = if page == Page::NotAllowed {
        rows.item(
            row("gateway-shared", SHARED)
                .description_element(said(
                    "gateway-shared-problem",
                    IconName::CircleAlert,
                    Tone::Danger,
                    "Your account can't add credentials there, and every session needs one for its model. Ask the \
                     gateway's administrator to allow it.",
                    cx,
                ))
                .action(again("gateway-shared-again"))
                .action(more()),
        )
    } else {
        rows
    };
    FormSection::new("gateways-section", "Where sandboxes run")
        .child(
            column()
                .gap(Space::Md)
                .child(surface(rows, cx))
                // Nothing set up yet: one thing to do, a template.
                .when(page != Page::First, |section| {
                    section.child(
                        div()
                            .flex()
                            .child(Button::new("add-gateway", "Connect to a gateway…").leading_icon(IconName::Plus)),
                    )
                }),
        )
        .into_any_element()
}

/// No gateway to run sandboxes, so no template either: what they are for, and how to have one.
fn no_gateway() -> AnyElement {
    FormSection::new("gateways-section", "Where sandboxes run")
        .child(
            column()
                .gap(Space::Md)
                .child(
                    Label::secondary(
                        "In a sandbox, an agent works on its own clone, away from your files, and reaches only the \
                         network you allow.",
                    )
                    .id("sandboxes-about"),
                )
                .child(
                    Label::secondary("They run in OpenShell, which wasn't found on this computer.").id("gateways-none"),
                )
                .child(
                    div()
                        .flex()
                        .gap(Space::Sm)
                        .child(
                            Button::new("install-openshell", "Install OpenShell")
                                .variant(ButtonVariant::Primary)
                                .leading_icon(IconName::ExternalLink),
                        )
                        .child(Button::new("add-gateway", "Connect to a gateway…")),
                ),
        )
        .into_any_element()
}

// A template's fields.

/// The states of a template's fields.
struct Fields {
    form: Form,
    name: Entity<InputState>,
    image: Entity<InputState>,
    hosts: Entity<TextareaState>,
    cpus: Entity<InputState>,
    memory: Entity<InputState>,
    variables: [(Entity<InputState>, Entity<InputState>); 2],
    place: Entity<SelectState<SearchableVec<&'static str>>>,
    delete_after: Entity<InputState>,
}

impl Fields {
    fn new(form: Form, window: &mut Window, cx: &mut App) -> Self {
        let filled = form != Form::New;
        let mut input = |value: &'static str, placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(placeholder)
            })
        };
        let name = input(if filled { RUST } else { "" }, "Rust, 8 GB");
        let image = input(
            if filled { RUST_IMAGE } else { "" },
            "Gargouille's image, for the agent you start",
        );
        let (cpus, memory, delete_after) = (input("4", ""), input("8", ""), input("30", "Never"));
        let variables = [
            (input("RUST_BACKTRACE", ""), input("1", "")),
            (input("CARGO_REGISTRY_TOKEN", ""), input("", "Value")),
        ];
        Self {
            form,
            name,
            image,
            hosts: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(3)
                    .placeholder("docs.example.com")
                    .default_value(if filled {
                        "docs.example.com\n*.internal.example.com\ndb.example.com:5432"
                    } else {
                        ""
                    })
            }),
            cpus,
            memory,
            variables,
            place: cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(vec![LOCAL, SHARED]),
                    Some(IndexPath::default()),
                    window,
                    cx,
                )
            }),
            delete_after,
        }
    }

    /// The form in a dialog: what is seldom touched folded at its end.
    fn dialog(&self, cx: &App) -> Div {
        let test = if self.form == Form::New {
            Test::NotRun
        } else {
            Test::Passed
        };
        column()
            .gap(Space::Lg)
            .child(self.name_field())
            .child(image_field("template", &self.image, test, cx))
            .child(access_field())
            .child(FormSection::new("network-section", "Network").child(self.network()))
            .child(FormSection::new("size-section", "Size").child(self.size()))
            .child(self.advanced(false, cx))
    }

    /// What is seldom touched; folded, it says what it holds.
    fn advanced(&self, open: bool, cx: &App) -> Collapsible {
        let folded = if self.form == Form::New {
            "Variables, deletion"
        } else {
            "2 variables, deleted after 30 days"
        };
        Collapsible::new("template-advanced", "Advanced")
            .when(!open, |part| part.description(folded))
            .open(open)
            .content(
                column()
                    .gap(Space::Lg)
                    .child(Field::new("template-variables-field", "Variables").control(self.variables(cx)))
                    .child(self.place_field())
                    .child(own_settings())
                    .child(self.delete_field()),
            )
    }

    fn name_field(&self) -> Field {
        Field::new("template-name-field", "Name").control(Input::new("template-name", &self.name, "Name"))
    }

    /// What its sandboxes may reach: what they always can, the registries, then other hosts.
    fn network(&self) -> Div {
        column()
            .gap(Space::Md)
            .child(
                Label::secondary("Always allowed: the session's repository and its model's provider.")
                    .id("network-always"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Md)
                    .child(
                        column()
                            .flex_1()
                            .child(
                                Label::new("Package registries")
                                    .typography(Typography::Sm)
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(Label::secondary(
                                "To download from crates.io, npm, PyPI and others, not to publish.",
                            )),
                    )
                    .child(
                        Switch::new("network-packages", "Package registries")
                            .label_hidden(true)
                            .checked(true),
                    ),
            )
            .child(
                Field::new("network-hosts-field", "Other hosts")
                    .description("One per line. *.example.com is all its subdomains. Any other host is refused.")
                    .control(Textarea::new("network-hosts", &self.hosts, "Other hosts").prose(true)),
            )
    }

    fn size(&self) -> FieldRow {
        let unit = |id: &'static str, unit: &'static str| Label::secondary(unit).id(id);
        FieldRow::new("template-size")
            .field(Field::new("template-cpus-field", "CPUs").control(Input::new("template-cpus", &self.cpus, "CPUs")))
            .field(Field::new("template-memory-field", "Memory").control(
                Input::new("template-memory", &self.memory, "Memory, in GB").trailing(unit("memory-unit", "GB")),
            ))
    }

    fn variables(&self, cx: &App) -> Div {
        let list = KeyValueList::new("template-variables", "Variables", "Name", "Value")
            .rows(self.variables.iter().map(|(name, value)| KeyValueRow::new(name, value)))
            .on_add("Add a variable", |_, _, _| {})
            .on_remove("Remove", |_, _, _| {});
        column().gap(Space::Sm).child(list).child(said(
            "variables-secret",
            IconName::TriangleAlert,
            Tone::Warning,
            "CARGO_REGISTRY_TOKEN looks like a secret. The agent can read every variable, and they are kept in \
             plain text.",
            cx,
        ))
    }

    /// Shown with two gateways only.
    fn place_field(&self) -> Field {
        Field::new("template-place-field", "Where it runs").control(Select::new(
            "template-place",
            &self.place,
            "Where it runs",
        ))
    }

    /// Last, so that it can be left out.
    fn delete_field(&self) -> Field {
        Field::new("template-delete-field", "Delete after")
            .description("Its sandboxes are deleted while Gargouille runs, never while it is closed. Empty: kept.")
            .control(
                Input::new(
                    "template-delete",
                    &self.delete_after,
                    "Delete after, in days without use",
                )
                .trailing(Label::secondary("days without use").id("delete-unit")),
            )
    }
}

/// The image, the button that tests it, and what the test says.
fn image_field(id: &'static str, image: &Entity<InputState>, test: Test, cx: &App) -> Field {
    let line = |part: &'static str, icon, tone, text: &'static str| {
        div()
            .id(eid(id, part))
            .child(said("image-test", icon, tone, text, cx))
            .into_any_element()
    };
    let agents = || {
        line(
            "agents",
            IconName::CircleCheck,
            Tone::Success,
            "Agents · Claude, Gemini CLI, OpenCode",
        )
    };
    let tools = || line("tools", IconName::CircleCheck, Tone::Success, "Tools · git, bash");
    let result = match test {
        Test::NotRun => vec![
            Label::secondary("A Linux image with an agent, git and bash in it.")
                .id(eid(id, "about"))
                .into_any_element(),
        ],
        Test::Running => vec![
            div()
                .flex()
                .items_center()
                .gap(Space::Sm)
                .child(
                    Label::secondary("Getting the image, 1 min 12 s. The first time can take minutes.")
                        .id(eid(id, "running"))
                        .flex_1(),
                )
                .into_any_element(),
        ],
        Test::Passed => vec![agents(), tools()],
        Test::NotFound => vec![line(
            "missing",
            IconName::CircleX,
            Tone::Danger,
            "Image not found. Check its name, and that the gateway may read this registry.",
        )],
        Test::NoAgent => vec![
            line(
                "no-agent",
                IconName::CircleX,
                Tone::Danger,
                "No agent in it, so no session can start. Add one, such as claude-agent-acp.",
            ),
            tools(),
        ],
    };
    let failed = matches!(test, Test::NotFound | Test::NoAgent);
    let button = if test == Test::Running {
        Button::new(eid(id, "stop"), "Stop")
    } else {
        Button::new(eid(id, "test"), "Test")
    };
    Field::new(eid(id, "image-field"), "Image").control(
        column()
            .gap(Space::Xs)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Sm)
                    .child(
                        Input::new(eid(id, "image"), image, "Image")
                            .invalid(failed)
                            .when(test == Test::Running, |input| {
                                input.trailing(Spinner::new(eid(id, "spinner"), "Testing").size(ControlSize::Sm))
                            })
                            .flex_1(),
                    )
                    .child(button),
            )
            .children(result),
    )
}

fn access_field() -> Field {
    Field::new("template-access-field", "Repository access").control(
        RadioGroup::new("template-access", "Repository access")
            .option_with_description(READ_ONLY.0, READ_ONLY.1)
            .option_with_description(READ_WRITE.0, READ_WRITE.1)
            .selected(Some(0)),
    )
}

/// Shown only when the file holds settings of the provider's own: Gargouille doesn't read them.
fn own_settings() -> Field {
    Field::new("template-own-field", "OpenShell's own settings").control(
        div()
            .flex()
            .items_center()
            .gap(Space::Md)
            .child(
                Label::secondary("sandboxes.toml has some for this template. They are kept as they are.")
                    .id("template-own")
                    .flex_1(),
            )
            .child(
                Button::new("open-file", "Open the file")
                    .size(ControlSize::Sm)
                    .leading_icon(IconName::ExternalLink),
            ),
    )
}

/// The form over the settings, its name focused.
fn open_form(form: Form, window: &mut Window, cx: &mut App) {
    let fields = cx.new(|cx| Fields::new(form, window, cx));
    let name = fields.read(cx).name.clone();
    open_dialog(window, cx, move |_, _| {
        let fields = fields.clone();
        let dialog = if form == Form::New {
            Dialog::new("New template").description("What a session's sandbox is made from.")
        } else {
            Dialog::new(format!("Edit {RUST}")).description("A change applies to the next sessions.")
        };
        dialog
            .width(Width::Sheet)
            .body(move |_, cx| fields.read(cx).dialog(cx).into_any_element())
            .action("Cancel", false, |_, _, _| {})
            .action(if form == Form::New { "Add" } else { "Save" }, true, |_, _, _| {})
    });
    if form == Form::New {
        name.update(cx, |name, cx| name.focus(window, cx));
    }
}

/// The other variant: a template as a page of the settings, nothing folded, each change written
/// as it is made.
fn template_page(fields: &Fields, cx: &App) -> Vec<AnyElement> {
    let part = |id: &'static str, title: &'static str, body: AnyElement| {
        FormSection::new(id, title)
            .child(column().max_w(Width::Sheet).child(body))
            .into_any_element()
    };
    vec![
        part(
            "template-section",
            "Template",
            column()
                .gap(Space::Lg)
                .child(
                    Label::secondary("Kept in sandboxes.toml. A change applies to the next sessions.")
                        .id("template-applies"),
                )
                .child(fields.name_field())
                .child(image_field("template", &fields.image, Test::Passed, cx))
                .child(access_field())
                .into_any_element(),
        ),
        part("network-section", "Network", fields.network().into_any_element()),
        part("size-section", "Size", fields.size().into_any_element()),
        part(
            "variables-section",
            "Variables",
            fields.variables(cx).into_any_element(),
        ),
        part("delete-section", "Deletion", fields.delete_field().into_any_element()),
    ]
}

/// What the form keeps folded, open: two gateways to choose from, settings of `OpenShell`'s own in
/// the file.
fn advanced_open(window: &mut Window, cx: &mut App) -> AnyElement {
    let fields = window.use_keyed_state("advanced-fields", cx, |window, cx| Fields::new(Form::Edit, window, cx));
    column()
        .size_full()
        .p(Space::Lg)
        .child(fields.read(cx).advanced(true, cx))
        .into_any_element()
}

/// What the image's field says of its test: running, passed, failed.
fn test_states(window: &mut Window, cx: &mut App) -> AnyElement {
    let mut state = |key: &'static str, title: &'static str, value: &'static str, test: Test| {
        let image = window.use_keyed_state(key, cx, |window, cx| InputState::new(window, cx).default_value(value));
        column()
            .flex_1()
            .gap(Space::Md)
            .child(Label::secondary(title).id(eid(key, "title")))
            .child(image_field(key, &image, test, cx))
    };
    let running = state("running", "While it runs", RUST_IMAGE, Test::Running);
    let passed = state("passed", "Passed", RUST_IMAGE, Test::Passed);
    let missing = state(
        "missing",
        "Failed: no such image",
        "registry.example.com/agents/rust:1.9",
        Test::NotFound,
    );
    let no_agent = state(
        "no-agent",
        "Failed: no agent in it",
        "docker.io/library/rust:1.90",
        Test::NoAgent,
    );
    let row = |one: Div, two: Div| div().flex().gap(Space::Xxl).child(one).child(two);
    column()
        .size_full()
        .p(Space::Xl)
        .gap(Space::Xxl)
        .child(row(running, passed))
        .child(row(missing, no_agent))
        .into_any_element()
}
