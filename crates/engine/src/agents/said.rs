//! What a session's agent said since the user's last message: read once it is done working (a
//! turn, or a follow-up of its own), for the items it names there.

use gargouille_model::agent::{Entry, MessageRole, SessionKey, Window};
use gargouille_store::Reader;

/// The messages of session `key`'s agent since the user's last one, up to entry `end` when there is
/// one, the latest first: neither its
/// reasoning nor its tool calls, no blank one.
pub(crate) fn since_prompt(r: &Reader<'_>, key: SessionKey, end: Option<i64>) -> gargouille_store::Result<Vec<String>> {
    let turn = match r.last_user_message(key)? {
        Some(prompt) => r.transcript_window(key, Window::From(prompt))?,
        None => None,
    };
    Ok(turn
        .into_iter()
        .flat_map(|turn| turn.entries.into_iter().rev())
        .filter(|entry| end.is_none_or(|end| entry.seq <= end))
        .filter_map(|entry| match entry.entry {
            Entry::Message {
                role: MessageRole::Agent,
                text,
                ..
            } if !text.trim().is_empty() => Some(text),
            _ => None,
        })
        .collect())
}
