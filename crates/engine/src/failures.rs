//! What could not be had lately, not to be asked again for a while. A failure says something of the
//! connections there were when it was asked: once they changed, it counts no more, whenever it comes.

use std::collections::HashMap;

use gargouille_model::Timestamp;

/// Which connections something is asked of: taken before looking at them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Asking(u64);

/// What failed, by what was asked, when, and how (`T`).
#[derive(Debug)]
pub(crate) struct Failures<T> {
    /// Each is kept for this long, in milliseconds.
    kept_for: i64,
    now: u64,
    failed: HashMap<String, (Timestamp, T)>,
}

impl<T: Copy> Failures<T> {
    /// None yet; each kept for `kept_for` milliseconds.
    pub(crate) fn new(kept_for: i64) -> Self {
        Self {
            kept_for,
            now: 0,
            failed: HashMap::new(),
        }
    }

    /// Of the connections as they are now.
    pub(crate) fn asking(&self) -> Asking {
        Asking(self.now)
    }

    /// The connections changed: nothing asked before counts.
    pub(crate) fn forget(&mut self) {
        self.now += 1;
        self.failed.clear();
    }

    /// `what`, asked of `asking`, failed at `at`: kept unless the connections changed since.
    pub(crate) fn add(&mut self, asking: Asking, what: &str, at: Timestamp, how: T) {
        if asking == self.asking() {
            self.failed.insert(what.to_owned(), (at, how));
        }
    }

    /// How `what` failed, if it did lately, at `at`.
    pub(crate) fn of(&mut self, what: &str, at: Timestamp) -> Option<T> {
        self.failed
            .retain(|_, (failed, _)| at.0.saturating_sub(failed.0) < self.kept_for);
        self.failed.get(what).map(|(_, how)| *how)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_counts_for_a_while_and_until_the_connections_change() {
        let mut failures = Failures::new(100);
        let before = failures.asking();
        failures.add(before, "a", Timestamp(0), "gone");
        assert_eq!(failures.of("a", Timestamp(99)), Some("gone"));
        assert_eq!(failures.of("a", Timestamp(100)), None);

        failures.add(before, "a", Timestamp(200), "gone");
        failures.forget();
        assert_eq!(failures.of("a", Timestamp(200)), None);
        // Asked before, failed after.
        failures.add(before, "a", Timestamp(200), "gone");
        assert_eq!(failures.of("a", Timestamp(200)), None);
        failures.add(failures.asking(), "a", Timestamp(200), "gone");
        assert_eq!(failures.of("a", Timestamp(200)), Some("gone"));
    }
}
