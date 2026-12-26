//! What the lists of items share, the inbox's and the views': how a row says what is known of its
//! item, and several of them chosen at once (`Selection`).

mod selection;

use gargouille_ui::{ItemRow, RelativeTime};
use gpui_kit::ElementId;
use gpui_kit::prelude::*;

pub use self::selection::StartWith;
pub(crate) use self::selection::{Choice, ChosenItem, Selection};
use crate::state::Row;
use crate::text;

/// `item`, the row `id` of `row`, told what is known of it: its state in words, where it is, who
/// wrote it, why it is here and what the model made of it, when it changed. Never its checks nor
/// its comment count: they would cost a read per item (#797). The inbox's rows and a view's say the same.
pub(crate) fn with_facts(item: ItemRow, row: &Row, id: &str) -> ItemRow {
    let (short, full) = row.time.clone();
    item.state_label(text(&format!("state.{}", row.state.as_str())))
        .reference(row.reference.clone())
        .when_some(row.author.clone(), |item, author| {
            item.author(author, row.author_picture.clone())
        })
        .when_some(row.reason.clone(), |item, (reason, tone)| item.reason(reason, tone))
        .when_some(row.brief.clone(), ItemRow::brief)
        .time(RelativeTime::new(
            ElementId::Name(format!("{id}-time").into()),
            short,
            full,
        ))
}
