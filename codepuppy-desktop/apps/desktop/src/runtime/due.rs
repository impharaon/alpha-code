//! What has to be looked at again, each thing by one look at a time.
//!
//! A thing can be wanted while it is looked at: it may have changed after that look began, so another one follows
//! when that one has ended. Whoever began a look says what became of it: one that came to nothing is taken once more,
//! and then the thing is left to whoever wants it next.

use std::collections::BTreeSet;

/// The things of one kind that are wanted, and those a look is under way for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due<K> {
    wanted: BTreeSet<K>,
    on_its_way: BTreeSet<K>,
    /// Those whose last look came to nothing.
    failed: BTreeSet<K>,
}

impl<K> Default for Due<K> {
    fn default() -> Self {
        Self { wanted: BTreeSet::new(), on_its_way: BTreeSet::new(), failed: BTreeSet::new() }
    }
}

impl<K: Clone + Ord> Due<K> {
    pub fn want(&mut self, key: K) {
        self.wanted.insert(key);
    }

    pub fn want_each(&mut self, keys: impl IntoIterator<Item = K>) {
        self.wanted.extend(keys);
    }

    /// `key` is wanted no more. A look that is under way goes on.
    pub fn forget(&mut self, key: &K) {
        self.wanted.remove(key);
    }

    /// Nothing is wanted any more; what was is handed over. The looks that are under way go on.
    pub fn forget_all(&mut self) -> BTreeSet<K> {
        std::mem::take(&mut self.wanted)
    }

    /// The next thing to look at, which is on its way from now on. What is already waits until that look ended.
    pub fn take(&mut self) -> Option<K> {
        let next = self.wanted.difference(&self.on_its_way).next().cloned()?;
        self.wanted.remove(&next);
        self.on_its_way.insert(next.clone());
        Some(next)
    }

    /// Everything that is wanted, for one look at all of it. There is none while another look is under way.
    pub fn take_all(&mut self) -> BTreeSet<K> {
        if !self.on_its_way.is_empty() {
            return BTreeSet::new();
        }
        self.on_its_way = std::mem::take(&mut self.wanted);
        self.on_its_way.clone()
    }

    /// The look at `key` is over, whatever came of it.
    pub fn ended(&mut self, key: &K) {
        self.ended_with(key, true);
    }

    /// The look at `key` is over. When it was not `answered` the reason may be gone by now.
    pub fn ended_with(&mut self, key: &K, answered: bool) {
        self.on_its_way.remove(key);
        if !self.failed.remove(key) && !answered {
            self.failed.insert(key.clone());
            self.want(key.clone());
        }
    }

    /// Nobody looked at `key` after all, so it is wanted again.
    pub fn lost(&mut self, key: K) {
        self.ended(&key);
        self.want(key);
    }

    /// Whether a look at `key` is under way.
    pub fn is_on_its_way(&self, key: &K) -> bool {
        self.on_its_way.contains(key)
    }

    /// Whether something new of `key` is still to come.
    pub fn is_due(&self, key: &K) -> bool {
        self.wanted.contains(key) || self.is_on_its_way(key)
    }

    /// How many things are wanted that nobody took yet.
    pub fn len_wanted(&self) -> usize {
        self.wanted.len()
    }
}

#[cfg(test)]
mod tests {
    use super::Due;

    fn due(keys: &[&'static str]) -> Due<&'static str> {
        let mut due = Due::default();
        due.want_each(keys.iter().copied());
        due
    }

    #[test]
    fn a_thing_is_looked_at_once_and_again_when_it_was_wanted_meanwhile() {
        let mut due = due(&["a", "b", "a"]);
        assert_eq!((due.take(), due.take(), due.take()), (Some("a"), Some("b"), None));
        assert!(due.is_on_its_way(&"a") && due.is_due(&"a"));

        due.want("a");
        assert_eq!((due.take(), due.len_wanted()), (None, 1), "the look before is still under way");
        due.ended(&"b");
        assert_eq!((due.take(), due.is_due(&"b")), (None, false));
        due.ended(&"a");
        assert_eq!((due.is_due(&"a"), due.take(), due.take()), (true, Some("a"), None));
    }

    #[test]
    fn what_ended_is_done_with_and_what_was_lost_is_wanted_again() {
        let mut due = due(&["a", "b"]);
        assert_eq!((due.take(), due.take()), (Some("a"), Some("b")));
        due.ended(&"a");
        due.lost("b");
        assert_eq!((due.take(), due.take()), (Some("b"), None));
    }

    #[test]
    fn a_look_that_came_to_nothing_is_taken_once_more() {
        for (answered, taken) in [([false; 3], [true, true, false]), ([false, true, false], [true, true, false])] {
            let mut due = due(&["a"]);
            let looks = answered.map(|answered| {
                let is_taken = due.take().is_some();
                due.ended_with(&"a", answered);
                is_taken
            });
            assert_eq!(looks, taken);
            due.want("a");
            assert!(due.take().is_some(), "whoever wants it next is heard");
        }
    }

    #[test]
    fn one_look_takes_everything_and_the_next_waits_for_its_end() {
        let mut due = due(&["a", "b"]);
        assert_eq!(due.take_all(), ["a", "b"].into());
        due.want("c");
        assert_eq!(due.take_all(), [].into());
        due.ended(&"a");
        assert_eq!(due.take_all(), [].into(), "the look is over when all of it is");
        due.ended(&"b");
        assert_eq!((due.take_all(), due.take_all()), (["c"].into(), [].into()));
    }

    #[test]
    fn what_is_wanted_no_more_leaves_the_look_under_way_alone() {
        let mut due = due(&["a", "b", "c"]);
        assert_eq!(due.take(), Some("a"));
        due.want("a");
        due.forget(&"b");
        assert_eq!((due.is_due(&"b"), due.take()), (false, Some("c")));
        assert_eq!(due.forget_all(), ["a"].into());
        assert!(due.is_on_its_way(&"a") && due.is_on_its_way(&"c"));
        due.ended(&"a");
        assert_eq!((due.take(), due.len_wanted()), (None, 0));
    }
}
