//! Which changes of the packages each engine works by. One that runs loads its configuration again for a change, when
//! nothing runs in it. The code of a package it takes as it starts, and only then: such a change is another engine's.

use std::collections::BTreeSet;
use std::sync::Mutex;

use crate::client::wire::lock;

/// The changes of the packages since this process began, counted.
#[derive(Default)]
pub struct PackageChanges(Mutex<Noted>);

#[derive(Default)]
struct Noted {
    last: u64,
    /// Those that were of the code of a package.
    of_code: BTreeSet<u64>,
}

/// Which of the changes one engine works by.
#[derive(Default)]
pub struct LoadedPackages(Mutex<Loaded>);

#[derive(Default)]
struct Loaded {
    /// The last one.
    change: u64,
    /// It had nothing to do when it was asked to take up a change that only another engine does.
    waits_for_another: bool,
    /// It could not load its configuration again the last time it was to.
    has_failed: bool,
}

impl Loaded {
    /// The first change the engine did not take and never will.
    fn missed(&self, noted: &Noted) -> Option<u64> {
        noted.of_code.range(self.change.saturating_add(1)..).next().copied()
    }
}

impl LoadedPackages {
    /// Of an engine that starts and reads the packages as they are with `change`.
    pub fn at_start(change: u64) -> Self {
        Self(Mutex::new(Loaded { change, ..Loaded::default() }))
    }

    /// It could not load its configuration again. It may try a few times more by itself; the next message has another
    /// engine in its place at the latest ([`PackageChanges::is_behind`]).
    pub fn could_not(&self) {
        lock(&self.0).has_failed = true;
    }

    /// Whether it was free to take up a change that only another engine does: nothing is lost with it.
    pub fn waits_for_another(&self) -> bool {
        lock(&self.0).waits_for_another
    }
}

impl PackageChanges {
    /// The packages changed, `is_of_code` where the code of one did. Returns the number of that.
    pub fn note(&self, is_of_code: bool) -> u64 {
        let mut noted = lock(&self.0);
        noted.last = noted.last.saturating_add(1);
        if is_of_code {
            let last = noted.last;
            noted.of_code.insert(last);
        }
        noted.last
    }

    /// The number of the last one, and 0 before there was any.
    pub fn last(&self) -> u64 {
        lock(&self.0).last
    }

    /// Whether another engine has to take the place of the one of `loaded`: it did not take a change and never will, or
    /// could not load the last one.
    pub fn is_behind(&self, loaded: &LoadedPackages) -> bool {
        let loaded = lock(&loaded.0);
        loaded.has_failed || loaded.missed(&lock(&self.0)).is_some()
    }

    /// The engine of `loaded` loaded its configuration again for `change`, as nothing ran in it. It has the code of the
    /// packages that it started with.
    pub fn taken_up(&self, loaded: &LoadedPackages, change: u64) {
        let mut loaded = lock(&loaded.0);
        let missed = loaded.missed(&lock(&self.0)).filter(|missed| *missed <= change);
        loaded.change = loaded.change.max(missed.map_or(change, |missed| missed.saturating_sub(1)));
        loaded.waits_for_another |= missed.is_some();
        loaded.has_failed = false;
    }

    /// The last change that all of the `running` engines work by. One that starts later reads the packages as they are, so
    /// it is the last one of all where none runs. `None` before anything changed.
    pub fn all_have<'a>(&self, running: impl IntoIterator<Item = &'a LoadedPackages>) -> Option<u64> {
        let least = running.into_iter().map(|loaded| lock(&loaded.0).change).min();
        Some(least.unwrap_or_else(|| self.last())).filter(|change| *change > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red where an engine that loaded its configuration again counts as one that has the code of a package too: the page
    /// would say that a new tool works, which only the next engine has.
    #[test]
    fn the_code_of_a_package_is_taken_by_the_next_engine_and_everything_else_by_the_one_that_runs() {
        let (changes, runs) = (PackageChanges::default(), LoadedPackages::default());
        assert_eq!(changes.all_have([&runs]), None, "nothing changed yet");
        assert_eq!([false, true, false].map(|is_of_code| changes.note(is_of_code)), [1, 2, 3]);
        changes.taken_up(&runs, 1);
        assert_eq!((changes.all_have([&runs]), runs.waits_for_another()), (Some(1), false));
        assert!(changes.is_behind(&runs), "the second is not for it");
        changes.taken_up(&runs, 3);
        assert_eq!((changes.all_have([&runs]), runs.waits_for_another()), (Some(1), true));

        let next = LoadedPackages::at_start(changes.last());
        assert_eq!((changes.is_behind(&next), changes.all_have([&runs, &next])), (false, Some(1)));
        assert_eq!((changes.all_have([&next]), changes.all_have([])), (Some(3), Some(3)));
    }

    /// Red where a failure stays, or a word that comes late takes back what an engine has: the engine would be ended for a
    /// change it works by.
    #[test]
    fn one_that_could_not_load_is_behind_until_it_did() {
        let (changes, runs) = (PackageChanges::default(), LoadedPackages::default());
        let change = changes.note(false);
        assert!(!changes.is_behind(&runs), "it takes that by itself");
        runs.could_not();
        assert!(changes.is_behind(&runs));
        changes.taken_up(&runs, change);
        assert!(!changes.is_behind(&runs));
        let later = changes.note(false);
        changes.taken_up(&runs, later);
        changes.taken_up(&runs, change);
        assert_eq!(changes.all_have([&runs]), Some(later));
    }
}
