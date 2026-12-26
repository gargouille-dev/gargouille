//! What an item's panel and its review share of what a link pointed at: saying it is not there.

use gargouille_model::ItemLink;
use gargouille_ui::Hint;
use gpui_kit::{App, ClickEvent, ElementId, SharedString, Window};

use crate::common::links::web_url;
use crate::common::words::text;

/// The note `id` saying, in the words `said`, that what `link` points at is not shown here: with
/// the link to open in the browser, as followed, and `dismiss`.
pub(crate) fn not_here(
    id: impl Into<ElementId>,
    said: impl Into<SharedString>,
    link: &ItemLink,
    dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Hint {
    let hint = Hint::new(id, said);
    let hint = match web_url(&link.url) {
        Some(url) => hint.on_action(text("item.open"), move |_, _, cx| cx.open_url(&url)),
        None => hint,
    };
    hint.on_close(text("item.pointed.dismiss"), dismiss)
}
