//! What the settings pages share: how a page is laid out, sections one under the other, each a quiet
//! label and a rule over its rows on one muted surface; and the lines their rows are made of. Built
//! from `gargouille-ui` components; one the catalogue lacks is here until it has it.

use gargouille_engine::ApiForm;
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{Radius, Space, Typography, TypographyExt as _, Width};
use gargouille_ui::{Alert, AlertVariant, FoundPage, FoundState, Item, ItemGroup, ItemVariant, Label, Separator};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, ElementId, Entity, Role, SharedString, TestSupportExt as _, div};

use crate::config::toml_file::{Refused, TomlFile};
use crate::text;

/// An element id made of a name and a connection's or a feed's id.
pub(super) fn eid(name: &str, id: &str) -> ElementId {
    ElementId::Name(format!("{name}-{id}").into())
}

/// A quiet fact at the end of a row: "Read only".
pub(super) fn note(id: ElementId, line: SharedString) -> Label {
    Label::secondary(line).id(id)
}

/// A line saying what is wrong, in the row it is about.
pub(super) fn problem_line(id: ElementId, line: SharedString, cx: &App) -> Label {
    Label::new(line)
        .id(id)
        .typography(Typography::Sm)
        .text_color(cx.colors().danger)
}

/// The host of a connection's address: `https://github.com/` → `github.com`.
pub(super) fn host(url: &str) -> String {
    let rest = url.trim().strip_prefix("https://").unwrap_or(url.trim());
    rest.trim_end_matches('/').to_owned()
}

/// An API form's name: "OpenAI API".
pub(super) fn form_name(form: ApiForm) -> SharedString {
    text(match form {
        ApiForm::OpenAi => "settings.provider.form.openai",
        ApiForm::Anthropic => "settings.provider.form.anthropic",
    })
}

/// What fills the room of a page: the page, or what stands for it (gone, unreadable).
pub(super) fn frame(content: impl IntoElement) -> Div {
    div().size_full().flex().child(content)
}

/// A column, filling its parent.
pub(super) fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}

/// A page of settings `id`, named `label`: its sections one under the other, at a page's width,
/// scrolling when they are taller than the window, and to the one of its settings `found` says a
/// search found.
pub(super) fn page(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    found: &Entity<FoundState>,
    sections: impl IntoIterator<Item = AnyElement>,
) -> impl IntoElement {
    column().flex_1().h_full().child(
        FoundPage::new(id, label, found).size_full().child(
            // As high as its sections: it scrolls, where shrinking would draw them over each other.
            column()
                .flex_shrink_0()
                .w_full()
                .max_w(Width::Page)
                .px(Space::Xl)
                .py(Space::Lg)
                .gap(Space::Xl)
                .children(sections),
        ),
    )
}

/// A titled part of a form: its name and a rule, then its body.
///
/// Stands in for the catalogue's form section (shadcn's field set legend), which it lacks:
/// [#271](https://github.com/gargouille-dev/gargouille/issues/271). Swap it for that component once it
/// exists.
pub(super) fn form_section(id: &str, title: impl Into<SharedString>, body: impl IntoElement) -> AnyElement {
    column()
        .gap(Space::Sm)
        .child(
            div()
                .flex()
                .items_center()
                .gap(Space::Sm)
                .child(Label::secondary(title).id(ElementId::Name(format!("{id}-title").into())))
                .child(
                    Separator::horizontal()
                        .id(ElementId::Name(format!("{id}-rule").into()))
                        .flex_1(),
                ),
        )
        .child(body)
        .into_any_element()
}

/// Fields side by side, sharing the row's width.
///
/// Stands in for the catalogue's multi-field row, which it lacks:
/// [#272](https://github.com/gargouille-dev/gargouille/issues/272). Swap it for that component once it
/// exists.
pub(super) fn field_row(fields: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    div()
        .flex()
        .gap(Space::Md)
        .children(fields.into_iter().map(|field| div().flex_1().min_w_0().child(field)))
        .into_any_element()
}

/// Rows on one muted surface, as an IDE groups the rows of a settings page: an [`ItemGroup`] in
/// a muted [`Item`], the catalogue having no surface of its own for it.
pub(super) fn surface(id: &str, label: impl Into<SharedString>, rows: ItemGroup, cx: &App) -> AnyElement {
    Item::new(ElementId::Name(format!("{id}-surface").into()))
        .variant(ItemVariant::Muted)
        .label(label)
        .header(rows)
        .p(Space::Xxs)
        .gap_0()
        .rounded(Radius::Lg.get(cx))
        .into_any_element()
}

/// A warning on the page, `said`. The kit's alert says nothing to assistive technology: its
/// wrapper does.
pub(super) fn warning(id: &'static str, said: SharedString) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Alert)
        .aria_label(said.clone())
        .child(Alert::new(
            ElementId::Name(format!("{id}-alert").into()),
            AlertVariant::Warning,
            said,
        ))
        .into_any_element()
}

/// What a page says of a settings file this version does not read, and so does not write: where
/// it is and why; the same words on every page showing that file. Nothing when it was read.
pub(super) fn file_refused<S: crate::config::toml_file::VersionedFile>(
    id: &'static str,
    file: &TomlFile<S>,
) -> Option<AnyElement> {
    let path = file.path().display().to_string();
    let said = match file.refused()? {
        Refused::Newer(_) => rust_i18n::t!("settings.file_refused.newer", path = path),
        Refused::Invalid(why) => rust_i18n::t!("settings.file_refused.invalid", path = path, why = why),
    };
    Some(warning(id, said.into_owned().into()))
}

#[cfg(test)]
mod tests {
    use super::host;

    #[test]
    fn a_host_is_the_address_without_its_scheme() {
        assert_eq!(host("https://github.com"), "github.com");
        assert_eq!(host("https://gitlab.example.com/"), "gitlab.example.com");
    }
}
