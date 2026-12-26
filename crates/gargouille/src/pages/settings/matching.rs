//! Finding a text in a name: whatever its case and its accents, the best first.

use std::ops::Range;

use icu_normalizer::DecomposingNormalizerBorrowed;

/// How well a name answers a search, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    /// It starts with the text.
    Starts,
    /// It holds the text.
    Holds,
    /// Only its other words do.
    Words,
}

/// Where a search was found in a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Match {
    pub(super) rank: Rank,
    /// The bytes of the name that match; none when only its other words do.
    pub(super) letters: Vec<Range<usize>>,
}

/// A text searched for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Query(Vec<char>);

impl Query {
    /// What `typed` searches for; none when it says nothing.
    pub(super) fn new(typed: &str) -> Option<Self> {
        let letters: Vec<char> = folded(typed.trim()).into_iter().map(|(letter, _)| letter).collect();
        (!letters.is_empty()).then_some(Self(letters))
    }

    /// Where it is in `name`, or whether it is in `words`, the other words that find it.
    pub(super) fn find(&self, name: &str, words: &str) -> Option<Match> {
        let letters = self.found_in(name);
        let rank = match letters.first() {
            Some(first) if first.start == 0 => Rank::Starts,
            Some(_) => Rank::Holds,
            None if !self.found_in(words).is_empty() => Rank::Words,
            None => return None,
        };
        Some(Match { rank, letters })
    }

    /// Every place it is in `text`, in bytes, none over another.
    fn found_in(&self, text: &str) -> Vec<Range<usize>> {
        let text = folded(text);
        let mut found = Vec::new();
        let mut at = 0;
        while let Some(here) = text.get(at..at + self.0.len()) {
            if here.iter().map(|(letter, _)| letter).eq(&self.0) {
                found.push(here[0].1.start..here[here.len() - 1].1.end);
                at += here.len();
            } else {
                at += 1;
            }
        }
        found
    }
}

/// The letters of `text` with neither case nor accents, each with the bytes it comes from: one
/// letter may come from several (an accent written apart), several from one (a ligature of cases).
fn folded(text: &str) -> Vec<(char, Range<usize>)> {
    let normalizer = DecomposingNormalizerBorrowed::new_nfd();
    let mut letters: Vec<(char, Range<usize>)> = Vec::new();
    for (start, char) in text.char_indices() {
        let end = start + char.len_utf8();
        for part in normalizer.normalize_iter(std::iter::once(char)) {
            if is_accent(part) {
                // Written apart, it is part of the letter before it.
                if let Some((_, bytes)) = letters.last_mut() {
                    bytes.end = end;
                }
            } else {
                letters.extend(part.to_lowercase().map(|lower| (lower, start..end)));
            }
        }
    }
    letters
}

/// Whether `char` is an accent put on the letter before it.
fn is_accent(char: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&char)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(typed: &str, name: &str, words: &str) -> Option<(Rank, Vec<String>)> {
        let found = Query::new(typed).unwrap().find(name, words)?;
        let letters = found.letters.into_iter().map(|bytes| name[bytes].to_owned());
        Some((found.rank, letters.collect()))
    }

    fn at(rank: Rank, letters: &[&str]) -> (Rank, Vec<String>) {
        (rank, letters.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn a_name_that_starts_with_it_is_before_one_that_holds_it_then_the_other_words() {
        assert_eq!(find("code", "Code font", ""), Some(at(Rank::Starts, &["Code"])));
        assert_eq!(find("font", "Code font", ""), Some(at(Rank::Holds, &["font"])));
        assert_eq!(find("font", "Text size", "font size, zoom"), Some(at(Rank::Words, &[])));
        assert_eq!(find("font", "Density", "compact"), None);
        assert!(Rank::Starts < Rank::Holds && Rank::Holds < Rank::Words);
    }

    #[test]
    fn neither_case_nor_accents_count() {
        assert_eq!(find("DENS", "Densité", ""), Some(at(Rank::Starts, &["Dens"])));
        assert_eq!(find("densite", "Densité", ""), Some(at(Rank::Starts, &["Densité"])));
        assert_eq!(find("ité", "Densite", ""), Some(at(Rank::Holds, &["ite"])));
        // The accent written apart, as macOS may give it.
        assert_eq!(find("e", "e\u{301}a", ""), Some(at(Rank::Starts, &["e\u{301}"])));
        // One letter that is two in lower case.
        assert_eq!(
            find("stanbul", "\u{130}stanbul", ""),
            Some(at(Rank::Holds, &["stanbul"]))
        );
    }

    #[test]
    fn every_place_it_is_at_is_marked() {
        assert_eq!(find("en", "Open menu", ""), Some(at(Rank::Holds, &["en", "en"])));
        assert_eq!(find("aa", "aaaaa", ""), Some(at(Rank::Starts, &["aa", "aa"])));
    }

    #[test]
    fn nothing_typed_searches_for_nothing() {
        assert_eq!(Query::new(""), None);
        assert_eq!(Query::new("  "), None);
        assert_eq!(Query::new(" font "), Query::new("font"));
    }
}
