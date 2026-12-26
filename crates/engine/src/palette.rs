//! The command palette's search over items (#686): the items opened lately when nothing is typed
//! (#759), a link pasted, a reference typed, free text over the full-text index of stored items
//! (`gargouille_store`'s `item_search`), and a search at a source when the user asks for it.
//!
//! The store part is a round's ([`RoundQuery::palette`]): what it finds is of one state of the
//! store. It never reads a source: a link to an item not stored is given alone
//! ([`PaletteResults::link`]) and read when the user opens it; a search at a source runs only when
//! asked ([`forge_search`]).

use std::collections::HashSet;

use gargouille_model::{Item, ItemKey, ItemLink, Revision};
use gargouille_source::Lookup;
use gargouille_store::{SearchField, Snippet, TextHit};

use crate::round::{self, RoundQuery};
use crate::{Result, Shared, fetch};

/// How many items the palette's search lists at most.
pub const PALETTE_ITEMS: usize = 20;

/// How many items opened lately the palette lists at most, nothing typed: a short list.
pub const PALETTE_RECENT: usize = 4;

/// What the palette found for a text, read from one state of the store.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteResults {
    /// The store's revision it was read at.
    pub revision: Revision,
    /// The items found, the best first: a reference typed or a link pasted, then free text's
    /// matches, ranked.
    pub items: Vec<PaletteItem>,
    /// The link pasted, with what it points at in its item. When that item is stored, it is the
    /// one in [`items`](Self::items); when it is not, nothing was read: the palette offers to open
    /// it ([`crate::Engine::fetch_item`] reads it when the user chooses it).
    pub link: Option<ItemLink>,
}

/// An item the palette found, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteItem {
    /// The item, stored.
    pub item: Item,
    /// How it was found.
    pub found: PaletteMatch,
}

/// How the palette found an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteMatch {
    /// The text is its reference, as its source writes it.
    Reference,
    /// The text is a link to it.
    Link,
    /// Nothing is typed: the user opened it lately.
    Recent,
    /// The text's words are in it.
    Text {
        /// The first field they matched in.
        field: SearchField,
        /// That field around the match.
        snippet: Snippet,
    },
}

/// What the palette was asked, read before the store: a link, or a text that may be a reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Asked {
    /// Nothing to search.
    Nothing,
    /// A link to an item, as a source kind reads it.
    Link(ItemLink),
    /// A text: its words are searched, and when it may be a reference, the stored items numbered
    /// `number` are its candidates.
    Text {
        /// The text, trimmed.
        text: String,
        /// What it would number, were it a reference: its last run of letters, digits, `-` and
        /// `_` (`12` of `acme/widget#12`, `KEY-12`), when it is one word holding a digit.
        number: Option<String>,
    },
}

impl Asked {
    /// Reads `text` as typed or pasted, against the source kinds of `shared`.
    pub(crate) fn read(shared: &Shared, text: &str) -> Self {
        let text = text.trim();
        if text.is_empty() {
            return Self::Nothing;
        }
        let one_word = !text.contains(char::is_whitespace);
        if one_word && let Some(link) = gargouille_source::parse_link(&shared.kinds, text) {
            return Self::Link(link);
        }
        let tail = text
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_alphanumeric() || *c == '-' || *c == '_')
            .last()
            .map_or("", |(start, _)| &text[start..]);
        let number = (one_word && tail.chars().any(|c| c.is_ascii_digit())).then(|| tail.to_owned());
        Self::Text {
            text: text.to_owned(),
            number,
        }
    }
}

/// What the store holds of what the palette was asked, read in a round's one read.
#[derive(Debug, Default)]
pub(crate) struct Stored {
    /// The item linked to, stored.
    link: Option<Item>,
    /// The stored items numbered as the text would be: its candidates as a reference.
    numbered: Vec<Item>,
    /// What the full-text index found.
    hits: Vec<TextHit>,
    /// Nothing typed: the items opened lately, the latest first.
    recent: Vec<Item>,
}

impl Stored {
    /// What `r` holds of `asked`.
    pub(crate) fn read_in(r: &gargouille_store::Reader<'_>, asked: &Asked) -> gargouille_store::Result<Self> {
        match asked {
            Asked::Nothing => Ok(Self {
                recent: r.items_opened_lately(PALETTE_RECENT)?,
                ..Self::default()
            }),
            Asked::Link(link) => Ok(Self {
                link: r.item(&link.key)?,
                ..Self::default()
            }),
            Asked::Text { text, number } => {
                let numbered = match number {
                    Some(number) => r.items_numbered(number)?,
                    None => Vec::new(),
                };
                // Room for the references found, which the index may find too.
                let hits = r.search_text(text, PALETTE_ITEMS + numbered.len())?;
                Ok(Self {
                    link: None,
                    numbered,
                    hits,
                    recent: Vec::new(),
                })
            }
        }
    }

    /// What the palette shows of it, at `revision`: the items opened lately, nothing typed; the
    /// item linked to; or the references first (those whose reference, as their kind writes it,
    /// is the text), then the index's matches.
    pub(crate) fn results(self, shared: &Shared, asked: &Asked, revision: Revision) -> PaletteResults {
        let link = match asked {
            Asked::Link(link) => Some(link.clone()),
            _ => None,
        };
        let mut items: Vec<PaletteItem> = self
            .link
            .into_iter()
            .map(|item| PaletteItem {
                item,
                found: PaletteMatch::Link,
            })
            .chain(self.recent.into_iter().map(|item| PaletteItem {
                item,
                found: PaletteMatch::Recent,
            }))
            .collect();
        if let Asked::Text { text, .. } = asked {
            items.extend(
                self.numbered
                    .into_iter()
                    .filter(|item| is_reference(&gargouille_source::reference(&shared.kinds, &item.key), text))
                    .map(|item| PaletteItem {
                        item,
                        found: PaletteMatch::Reference,
                    }),
            );
            let references: HashSet<ItemKey> = items.iter().map(|found| found.item.key.clone()).collect();
            items.extend(
                self.hits
                    .into_iter()
                    .filter(|hit| !references.contains(&hit.item.key))
                    .map(|hit| PaletteItem {
                        item: hit.item,
                        found: PaletteMatch::Text {
                            field: hit.field,
                            snippet: hit.snippet,
                        },
                    }),
            );
        }
        items.truncate(PALETTE_ITEMS);
        PaletteResults { revision, items, link }
    }
}

/// Whether `typed` names the item written `written` (`acme/widget#12`): the same, whatever the
/// case, or its end from a mark (`#12`, `!88`) or from a path's part (`widget#12`). A bare number
/// is no reference: `12` is searched as text.
fn is_reference(written: &str, typed: &str) -> bool {
    if written.eq_ignore_ascii_case(typed) {
        return true;
    }
    let Some(start) = written.len().checked_sub(typed.len()) else {
        return false;
    };
    let (Some(before), Some(end)) = (written.get(..start), written.get(start..)) else {
        return false;
    };
    end.eq_ignore_ascii_case(typed) && (typed.starts_with(|c: char| !c.is_alphanumeric()) || before.ends_with('/'))
}

/// [`crate::Engine::palette_search`]: a round asking for the palette alone.
pub(crate) async fn search(shared: &Shared, text: String) -> Result<PaletteResults> {
    let asked = RoundQuery {
        palette: Some(text),
        ..RoundQuery::default()
    };
    let round = round::read(shared, asked).await?;
    round.palette.unwrap_or_else(|| {
        Ok(PaletteResults {
            revision: round.revision,
            items: Vec::new(),
            link: None,
        })
    })
}

/// [`crate::Engine::forge_search`].
pub(crate) async fn forge_search(shared: &Shared, connection: String, text: String) -> Result<Vec<Item>> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    crate::ready(shared).await?;
    fetch::may_ask(shared, &connection, fetch::Asking::Search)?;
    let connector = shared.connector(&connection)?;
    let found = {
        let _slot = shared.fetches.slot().await?;
        connector.lookup(&Lookup::Search(text)).await
    };
    let items = match found {
        Ok(items) => items,
        Err(error) => {
            fetch::pass_by(shared, &connection, fetch::Asking::Search, &error);
            return Err(error.into());
        }
    };
    let stored = items.clone();
    let ((), commit) = shared
        .store(move |store| store.write(|w| stored.iter().try_for_each(|item| w.put_item(item))))
        .await?;
    shared.publish(commit);
    Ok(items)
}
