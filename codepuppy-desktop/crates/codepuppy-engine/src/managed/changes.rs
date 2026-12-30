//! Which changes of the packages each engine works by. One that runs loads its configuration again for a change, when
//! nothing runs in it. The code of a package it takes as it starts, and only then: such a change is another engine's.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use codepuppy_contracts::entities::EngineGeneration;

use crate::client::wire::lock;

/// The changes of the packages since this process began, counted, and the engines there are, each with what it works by:
/// both under one lock, so that whoever asks what all of them have looks at both at once.
#[derive(Default)]
pub struct PackageChanges(Mutex<Noted>);

#[derive(Default)]
struct Noted {
    last: u64,
    /// Those that were of the code of a package.
    of_code: BTreeSet<u64>,
    /// Every engine from the beginning of its start until it ended.
    engines: HashMap<EngineGeneration, Loaded>,
}

/// Which of the changes one engine works by.
#[derive(Clone, Copy, Default)]
struct Loaded {
    /// The last one.
    change: u64,
    /// It had nothing to do when it was asked to take up a change that only another engine does.
    waits_for_another: bool,
    /// It could not load its configuration again the last time it was to.
    has_failed: bool,
}

impl Noted {
    /// The first change that an engine which has `change` did not take and never will.
    fn missed(&self, change: u64) -> Option<u64> {
        self.of_code.range(change.saturating_add(1)..).next().copied()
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

    /// `engine` begins to start, and reads the packages from here on: as they are with the change this returns, or later.
    pub fn starts(&self, engine: EngineGeneration) -> u64 {
        let mut noted = lock(&self.0);
        let change = noted.last;
        noted.engines.insert(engine, Loaded { change, ..Loaded::default() });
        change
    }

    /// There is no `engine` any more, or its start came to nothing.
    pub fn ended(&self, engine: EngineGeneration) {
        lock(&self.0).engines.remove(&engine);
    }

    /// Whether another engine has to take the place of `engine`: that did not take a change and never will, or could not
    /// load the last one.
    pub fn is_behind(&self, engine: EngineGeneration) -> bool {
        let noted = lock(&self.0);
        noted.engines.get(&engine).is_some_and(|loaded| loaded.has_failed || noted.missed(loaded.change).is_some())
    }

    /// `engine` loaded its configuration again for `change`, as nothing ran in it. It has the code of the packages that it
    /// started with.
    pub fn taken_up(&self, engine: EngineGeneration, change: u64) {
        let mut noted = lock(&self.0);
        let Some(Loaded { change: had, waits_for_another, .. }) = noted.engines.get(&engine).copied() else { return };
        let missed = noted.missed(had).filter(|missed| *missed <= change);
        let has = Loaded {
            change: had.max(missed.map_or(change, |missed| missed.saturating_sub(1))),
            waits_for_another: waits_for_another || missed.is_some(),
            has_failed: false,
        };
        noted.engines.insert(engine, has);
    }

    /// `engine` could not load its configuration again. It may try a few times more by itself; the next message has another
    /// engine in its place at the latest ([`Self::is_behind`]).
    pub fn could_not(&self, engine: EngineGeneration) {
        if let Some(loaded) = lock(&self.0).engines.get_mut(&engine) {
            loaded.has_failed = true;
        }
    }

    /// Whether `engine` was free to take up a change that only another engine does: nothing is lost with it.
    pub fn waits_for_another(&self, engine: EngineGeneration) -> bool {
        lock(&self.0).engines.get(&engine).is_some_and(|loaded| loaded.waits_for_another)
    }

    /// The last change that every engine works by, also one that starts. The next one reads the packages as they are, so it
    /// is the last one of all where there is none. `None` before anything changed.
    pub fn all_have(&self) -> Option<u64> {
        let noted = lock(&self.0);
        let least = noted.engines.values().map(|loaded| loaded.change).min();
        Some(least.unwrap_or(noted.last)).filter(|change| *change > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNS: EngineGeneration = EngineGeneration::new(1);
    const NEXT: EngineGeneration = EngineGeneration::new(2);

    /// Red where an engine that loaded its configuration again counts as one that has the code of a package too: the page
    /// would say that a new tool works, which only the next engine has.
    #[test]
    fn the_code_of_a_package_is_taken_by_the_next_engine_and_everything_else_by_the_one_that_runs() {
        let changes = PackageChanges::default();
        assert_eq!((changes.starts(RUNS), changes.all_have()), (0, None), "nothing changed yet");
        assert_eq!([false, true, false].map(|is_of_code| changes.note(is_of_code)), [1, 2, 3]);
        changes.taken_up(RUNS, 1);
        assert_eq!((changes.all_have(), changes.waits_for_another(RUNS)), (Some(1), false));
        assert!(changes.is_behind(RUNS), "the second is not for it");
        changes.taken_up(RUNS, 3);
        assert_eq!((changes.all_have(), changes.waits_for_another(RUNS)), (Some(1), true));

        assert_eq!((changes.starts(NEXT), changes.is_behind(NEXT), changes.all_have()), (3, false, Some(1)));
        changes.ended(RUNS);
        assert_eq!(changes.all_have(), Some(3));
        changes.ended(NEXT);
        assert_eq!(changes.all_have(), Some(3));
    }

    /// Red where a failure stays, or a word that comes late takes back what an engine has: the engine would be ended for a
    /// change it works by.
    #[test]
    fn one_that_could_not_load_is_behind_until_it_did() {
        let changes = PackageChanges::default();
        changes.starts(RUNS);
        let change = changes.note(false);
        assert!(!changes.is_behind(RUNS), "it takes that by itself");
        changes.could_not(RUNS);
        assert!(changes.is_behind(RUNS));
        changes.taken_up(RUNS, change);
        assert!(!changes.is_behind(RUNS));
        let later = changes.note(false);
        changes.taken_up(RUNS, later);
        changes.taken_up(RUNS, change);
        assert_eq!(changes.all_have(), Some(later));
    }

    /// Red where an engine counts only once it runs, or the last change is looked up after the engines were: a change that
    /// comes while one starts would be said to work in all of them, and that one still has the packages from before it.
    #[test]
    fn what_changes_while_an_engine_starts_is_what_it_has_yet_to_take_up() {
        let changes = PackageChanges::default();
        changes.note(false);
        assert_eq!((changes.starts(RUNS), changes.note(false)), (1, 2));
        assert_eq!(changes.all_have(), Some(1), "it reads them meanwhile, and nobody knows when");
        changes.taken_up(RUNS, 2);
        assert_eq!(changes.all_have(), Some(2));
        // The next one is begun, and its start comes to nothing.
        assert_eq!((changes.starts(NEXT), changes.note(false)), (2, 3));
        changes.taken_up(RUNS, 3);
        assert_eq!(changes.all_have(), Some(2));
        changes.ended(NEXT);
        assert_eq!(changes.all_have(), Some(3));
    }
}
