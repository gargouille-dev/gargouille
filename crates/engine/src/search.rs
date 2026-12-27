//! Searching what the feeds brought: free text and qualifiers, the one parser behind the inbox's
//! search and the views' filter field.
//!
//! A search is words separated by spaces, all of which an item must match:
//!
//! - a word alone is free text, found in the item's title, its reference (`acme/widget#12`) or
//!   its labels, whatever the case;
//! - `repo:acme/widget` (or `repo:widget`, the last part) keeps the items of a repository or
//!   project; for a ticket, its project (`repo:KAFKA`);
//! - `author:ada` keeps what that login opened (`@ada` too);
//! - `reason:review_requested` keeps what a feed brought for that reason ([`Reason`]'s names,
//!   `-` or `_` alike);
//! - `is:` an item's state (`open`, `closed` (done or not), `merged`, `draft`, `completed`), where it is
//!   in the inbox (`done` for marked done, `needs-me`, `later`, `dismissed`), whether it is
//!   `unread` or `read`, or its type (`pr`, `mr`, `change` for either, `issue`, `ticket`);
//! - `from:` the connection, the source kind (`github`) or the feed that brought it;
//! - `label:bug` keeps the items with that label.
//!
//! A `-` before a word keeps what does **not** match it (`-is:draft`, `-author:renovate`);
//! double quotes keep spaces in a word (`label:"good first issue"`), and what they hold is free
//! text (`"is:open"`, `"-foo"`). A qualifier not known stays free text; one with nothing after
//! its colon yet (being typed: `author:`, `author:@`, `repo:/`) is left out; a value `reason:`
//! or `is:` does not know keeps nothing.

use gargouille_model::{Care, ItemState, ItemType, Reason};

use crate::inbox::InboxRow;

/// A search, parsed: every term must match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Search {
    terms: Vec<Term>,
}

/// One word of a search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// Keeps what does not match.
    pub negated: bool,
    /// What it matches.
    pub filter: Filter,
}

/// What a term matches. Values are kept in lower case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    /// Free text: in the title, the reference or a label.
    Text(String),
    /// `repo:`: the repository or project.
    Repo(String),
    /// `author:`: who opened it.
    Author(String),
    /// `label:`: one of its labels.
    Label(String),
    /// `reason:`: why a feed brought it; `None` for a reason not known (keeps nothing).
    Reason(Option<Reason>),
    /// `is:`; `None` for a value not known (keeps nothing).
    Is(Option<Is>),
    /// `from:`: its connection, source kind or feed.
    From(String),
}

/// What `is:` asks of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Is {
    /// In this state at its source.
    State(ItemState),
    /// Closed at its source, done or not, as the forges mean it. A merged change is not.
    Closed,
    /// Marked done in the inbox.
    Done,
    /// Unread in at least one feed.
    Unread,
    /// Read in every feed.
    Read,
    /// Not done, with this care.
    Care(Care),
    /// Of this type.
    Type(ItemType),
    /// A pull or a merge request.
    Change,
}

impl Search {
    /// Parses what the user typed. Never fails: what is not understood is free text, or keeps
    /// nothing (see the module's documentation).
    #[must_use]
    pub fn parse(said: &str) -> Self {
        Self {
            terms: words(said).iter().filter_map(term).collect(),
        }
    }

    /// Whether it keeps everything: nothing typed, or only qualifiers being typed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Its terms.
    #[must_use]
    pub fn terms(&self) -> &[Term] {
        &self.terms
    }

    /// Whether `row`, written `reference` by its source, matches every term.
    #[must_use]
    pub fn matches(&self, row: &InboxRow, reference: &str) -> bool {
        // The free text, lowered once for every text term.
        let mut text: Option<String> = None;
        self.terms.iter().all(|term| {
            let found = match &term.filter {
                Filter::Text(word) => text
                    .get_or_insert_with(|| haystack(row, reference))
                    .contains(word.as_str()),
                filter => matches(filter, row),
            };
            found != term.negated
        })
    }
}

/// The free text of `row`: its title, reference and labels, in lower case.
fn haystack(row: &InboxRow, reference: &str) -> String {
    let mut text = format!("{}\n{reference}", row.item.title);
    for label in &row.item.labels {
        text.push('\n');
        text.push_str(&label.name);
    }
    text.to_lowercase()
}

/// Whether qualifier `filter` holds for `row`.
fn matches(filter: &Filter, row: &InboxRow) -> bool {
    let item = &row.item;
    match filter {
        Filter::Text(_) => true,
        Filter::Repo(repo) => {
            let container = item.key.container().to_lowercase();
            container == *repo || container.ends_with(&format!("/{repo}"))
        }
        Filter::Author(author) => item
            .author
            .as_deref()
            .is_some_and(|said| said.to_lowercase() == *author),
        Filter::Label(label) => item.labels.iter().any(|said| said.name.to_lowercase() == *label),
        Filter::Reason(reason) => reason.is_some_and(|reason| row.reasons.contains(&reason)),
        Filter::Is(is) => is.is_some_and(|is| holds(is, row)),
        Filter::From(from) => {
            item.connection.to_lowercase() == *from
                || item.key.kind().to_lowercase() == *from
                || row.feeds.iter().any(|feed| feed.to_lowercase() == *from)
        }
    }
}

/// Whether `is` holds for `row`.
fn holds(is: Is, row: &InboxRow) -> bool {
    match is {
        Is::State(state) => row.item.state == state,
        Is::Closed => matches!(row.item.state, ItemState::Closed | ItemState::Done),
        Is::Done => row.done,
        Is::Unread => row.unread,
        Is::Read => !row.unread,
        Is::Care(care) => !row.done && row.care == care,
        Is::Type(item_type) => row.item.item_type == item_type,
        Is::Change => matches!(row.item.item_type, ItemType::PullRequest | ItemType::MergeRequest),
    }
}

/// A word of what was typed, and where its first double quote opened (in characters), if any.
struct Word {
    text: String,
    quoted_at: Option<usize>,
}

/// Splits `said` on spaces, keeping what is in double quotes together (the quotes go).
fn words(said: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut word = Word {
        text: String::new(),
        quoted_at: None,
    };
    let mut quoted = false;
    for c in said.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.quoted_at.get_or_insert(word.text.chars().count());
            }
            c if c.is_whitespace() && !quoted => {
                if !word.text.is_empty() {
                    words.push(std::mem::replace(
                        &mut word,
                        Word {
                            text: String::new(),
                            quoted_at: None,
                        },
                    ));
                }
            }
            c => word.text.push(c),
        }
    }
    if !word.text.is_empty() {
        words.push(word);
    }
    words
}

/// The term `word` is; `None` when it says nothing yet (`-`, `author:`, `author:@`). What is
/// quoted is free text: a dash or a colon inside the quotes is part of it (`"-foo"`,
/// `-"is:open"`).
fn term(word: &Word) -> Option<Term> {
    // Where the quotes opened, from the start of what follows a negating dash.
    let (negated, text, quoted_at) = match word.text.strip_prefix('-') {
        Some(_) if word.quoted_at == Some(0) => (false, word.text.as_str(), Some(0)),
        Some(rest) if !rest.is_empty() => (true, rest, word.quoted_at.map(|at| at.saturating_sub(1))),
        Some(_) => return None,
        None => (false, word.text.as_str(), word.quoted_at),
    };
    let lower = text.to_lowercase();
    let filter = match lower.split_once(':') {
        // A qualifier's name is never quoted: `"is:open"` is the words, `label:"a b"` a label.
        Some((name, value)) if QUALIFIERS.contains(&name) && quoted_at.is_none_or(|at| at > name.chars().count()) => {
            qualifier(name, value)?
        }
        _ => Filter::Text(lower),
    };
    Some(Term { negated, filter })
}

/// The qualifiers known, before their colon.
const QUALIFIERS: [&str; 6] = ["repo", "author", "label", "reason", "is", "from"];

/// The filter of qualifier `name` with `value` (both in lower case); `None` while the value says
/// nothing yet (`author:`, `author:@`, `repo:/`): it is being typed.
fn qualifier(name: &str, value: &str) -> Option<Filter> {
    let value = match name {
        "repo" => value.trim_matches('/'),
        "author" => value.trim_start_matches('@'),
        _ => value,
    }
    .trim()
    .to_owned();
    if value.is_empty() {
        return None;
    }
    Some(match name {
        "repo" => Filter::Repo(value),
        "author" => Filter::Author(value),
        "label" => Filter::Label(value),
        "reason" => Filter::Reason(value.replace('-', "_").parse().ok()),
        "is" => Filter::Is(is(&value)),
        _ => Filter::From(value),
    })
}

/// What `is:value` asks; `None` when the value is not known.
fn is(value: &str) -> Option<Is> {
    Some(match value.replace('_', "-").as_str() {
        "open" => Is::State(ItemState::Open),
        "closed" => Is::Closed,
        "merged" => Is::State(ItemState::Merged),
        "draft" => Is::State(ItemState::Draft),
        "completed" => Is::State(ItemState::Done),
        "done" => Is::Done,
        "unread" => Is::Unread,
        "read" => Is::Read,
        "needs-me" => Is::Care(Care::NeedsMe),
        "later" => Is::Care(Care::Later),
        "dismissed" => Is::Care(Care::Dismissed),
        "pr" | "pull-request" => Is::Type(ItemType::PullRequest),
        "mr" | "merge-request" => Is::Type(ItemType::MergeRequest),
        "issue" => Is::Type(ItemType::Issue),
        "ticket" => Is::Type(ItemType::Ticket),
        "change" => Is::Change,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use gargouille_model::{Item, ItemKey, Label, Timestamp};

    use super::*;

    fn filters(said: &str) -> Vec<(bool, Filter)> {
        Search::parse(said)
            .terms
            .into_iter()
            .map(|term| (term.negated, term.filter))
            .collect()
    }

    #[test]
    fn words_are_free_text_in_lower_case() {
        assert_eq!(
            filters("Cache  reader"),
            [
                (false, Filter::Text("cache".into())),
                (false, Filter::Text("reader".into()))
            ]
        );
        assert!(Search::parse("   ").is_empty());
    }

    #[test]
    fn qualifiers_parse_with_their_values() {
        assert_eq!(
            filters("repo:Acme/Widget/ author:@Ada label:bug reason:review-requested is:draft from:github"),
            [
                (false, Filter::Repo("acme/widget".into())),
                (false, Filter::Author("ada".into())),
                (false, Filter::Label("bug".into())),
                (false, Filter::Reason(Some(Reason::ReviewRequested))),
                (false, Filter::Is(Some(Is::State(ItemState::Draft)))),
                (false, Filter::From("github".into())),
            ]
        );
    }

    #[test]
    fn every_is_value_is_known() {
        for (value, is) in [
            ("open", Is::State(ItemState::Open)),
            ("closed", Is::Closed),
            ("merged", Is::State(ItemState::Merged)),
            ("completed", Is::State(ItemState::Done)),
            ("done", Is::Done),
            ("unread", Is::Unread),
            ("read", Is::Read),
            ("needs-me", Is::Care(Care::NeedsMe)),
            ("needs_me", Is::Care(Care::NeedsMe)),
            ("later", Is::Care(Care::Later)),
            ("dismissed", Is::Care(Care::Dismissed)),
            ("pr", Is::Type(ItemType::PullRequest)),
            ("mr", Is::Type(ItemType::MergeRequest)),
            ("issue", Is::Type(ItemType::Issue)),
            ("ticket", Is::Type(ItemType::Ticket)),
            ("change", Is::Change),
        ] {
            assert_eq!(
                filters(&format!("is:{value}")),
                [(false, Filter::Is(Some(is)))],
                "is:{value}"
            );
        }
    }

    #[test]
    fn a_dash_negates_and_quotes_keep_spaces() {
        assert_eq!(
            filters(r#"-is:draft label:"good first issue" -"two words""#),
            [
                (true, Filter::Is(Some(Is::State(ItemState::Draft)))),
                (false, Filter::Label("good first issue".into())),
                (true, Filter::Text("two words".into())),
            ]
        );
    }

    #[test]
    fn what_is_being_typed_is_left_out_and_what_is_unknown_is_kept_apart() {
        assert!(Search::parse("author: - is:").is_empty(), "nothing after the colon yet");
        assert_eq!(filters("http://x"), [(false, Filter::Text("http://x".into()))]);
        assert_eq!(filters("is:nope"), [(false, Filter::Is(None))]);
        assert_eq!(filters("reason:nope"), [(false, Filter::Reason(None))]);
    }

    #[test]
    fn a_qualifier_with_only_its_punctuation_is_still_being_typed() {
        assert!(Search::parse("author:@ repo:/ repo:// -author:@").is_empty());
    }

    #[test]
    fn what_is_quoted_is_free_text() {
        assert_eq!(
            filters(r#""-foo" "is:open" -"is:draft""#),
            [
                (false, Filter::Text("-foo".into())),
                (false, Filter::Text("is:open".into())),
                (true, Filter::Text("is:draft".into())),
            ]
        );
    }

    fn row() -> InboxRow {
        InboxRow {
            item: Item {
                key: ItemKey::change("github", "github.com", "acme/widget", 12),
                connection: "work".into(),
                item_type: ItemType::PullRequest,
                title: "Add a cache in front of the reader".into(),
                state: ItemState::Open,
                url: String::new(),
                author: Some("Ada".into()),
                author_is_bot: false,
                created_at: None,
                updated_at: Timestamp(1),
                labels: vec![Label {
                    name: "Good first issue".into(),
                    color: None,
                }],
                stack: None,
                ext: None,
                author_avatar: None,
            },
            care: Care::NeedsMe,
            reason: Some(Reason::ReviewRequested),
            why: None,
            reasons: vec![Reason::ReviewRequested, Reason::Subscribed],
            unread: true,
            done: false,
            feeds: vec!["notifications".into()],
            by_me: false,
            moved: false,
            brief: None,
            author_picture: None,
        }
    }

    fn keeps(said: &str) -> bool {
        Search::parse(said).matches(&row(), "acme/widget#12")
    }

    #[test]
    fn free_text_is_found_in_the_title_reference_and_labels() {
        assert!(keeps(""));
        assert!(keeps("CACHE reader"));
        assert!(keeps("widget#12"));
        assert!(keeps("first"));
        assert!(!keeps("cache nothing"), "every word must match");
    }

    #[test]
    fn qualifiers_match_what_the_item_carries() {
        for said in [
            "repo:acme/widget",
            "repo:widget",
            "author:ada",
            "label:\"good first issue\"",
            "reason:subscribed",
            "reason:review_requested",
            "is:open is:pr is:change is:unread is:needs-me",
            "from:work",
            "from:github",
            "from:notifications",
            "-is:draft -is:done -author:renovate",
        ] {
            assert!(keeps(said), "{said}");
        }
        for said in [
            "repo:idget",
            "author:grace",
            "label:bug",
            "reason:mention",
            "is:merged",
            "is:mr",
            "is:read",
            "is:later",
            "is:done",
            "from:gitlab",
            "-is:open",
            "is:nope",
        ] {
            assert!(!keeps(said), "{said}");
        }
    }

    /// As on the forges: `is:closed` is closed for any reason, `is:completed` only as done.
    #[test]
    fn what_is_closed_is_closed_whether_done_or_not() {
        for (state, closed, completed) in [
            (ItemState::Closed, true, false),
            (ItemState::Done, true, true),
            (ItemState::Open, false, false),
            (ItemState::Merged, false, false),
        ] {
            let mut row = row();
            row.item.state = state;
            let keeps = |said: &str| Search::parse(said).matches(&row, "acme/widget#12");
            assert_eq!(
                (keeps("is:closed"), keeps("is:completed")),
                (closed, completed),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_tickets_project_is_its_repo() {
        let mut ticket = row();
        ticket.item.key = ItemKey::ticket("jira", "issues.apache.org", "KAFKA-21188");
        assert!(Search::parse("repo:kafka").matches(&ticket, "KAFKA-21188"));
        assert!(!Search::parse("repo:kaf").matches(&ticket, "KAFKA-21188"));
    }
}
