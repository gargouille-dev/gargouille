//! Which of two answers of the engine is the newer.

use gargouille_model::Revision;

/// The store's revision what a model shows was read at. An answer read at an earlier one is
/// older than what it shows, and dropped: a model's first read, made on its own, may end after a
/// round that read more recently (#675). One read at the same revision is taken: what the store
/// does not hold (the pictures kept, `providers.toml`) changes without a new revision.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ReadAt(Revision);

impl ReadAt {
    /// Whether an answer read `at` is to be shown: as new as what is shown, or newer. When it is,
    /// what is shown is of `at` from then on.
    pub(super) fn take(&mut self, at: Revision) -> bool {
        if at < self.0 {
            return false;
        }
        self.0 = at;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer read at an earlier revision than what a model shows is dropped: a first read
    /// made on its own that ends after a round never replaces what the round applied (#675).
    #[test]
    fn an_answer_older_than_what_is_shown_is_dropped() {
        let mut shown = ReadAt::default();
        assert!(shown.take(Revision(5)), "a round at 5");
        assert!(!shown.take(Revision(4)), "a first read at 4, ending after it");
        assert_eq!(shown, ReadAt(Revision(5)));
        assert!(
            shown.take(Revision(5)),
            "the same revision: what the store does not hold changed"
        );
        assert!(shown.take(Revision(6)));
    }
}
