//! The large parts of the application for a test that fetches nothing: what `RuntimesPort` says is what the test
//! told it, and every fetch is kept.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_settings::runtimes::{Declared, FetchEnd, OnDisk, RuntimeFetch, RuntimeId, RuntimesPort};

/// How large each of them is.
pub const DOCUMENTS_BYTES: u64 = 299_927_705;
pub const SPEECH_BYTES: u64 = 163_002_883;
/// Longer than any test waits on purpose.
const PATIENCE: Duration = Duration::from_secs(10);

struct Said {
    there: BTreeMap<RuntimeId, (Declared, OnDisk)>,
    ends: FetchEnd,
    is_held: bool,
    fetched: Vec<RuntimeId>,
}

#[derive(Clone)]
pub struct PlayedRuntimes(Arc<Mutex<Said>>);

impl PlayedRuntimes {
    /// Both are for this computer, and neither is there.
    pub fn new() -> Self {
        let declared = |version: &str, bytes| (Declared { version: version.to_owned(), bytes }, OnDisk::Nothing);
        let there = [
            (RuntimeId::Documents, declared("26.8.3", DOCUMENTS_BYTES)),
            (RuntimeId::Speech, declared("2024-07-17", SPEECH_BYTES)),
        ];
        let said = Said { there: there.into(), ends: FetchEnd::There, is_held: false, fetched: Vec::new() };
        Self(Arc::new(Mutex::new(said)))
    }

    fn said(&self) -> MutexGuard<'_, Said> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From now on this of `id` is there.
    pub fn finds(&self, id: RuntimeId, on_disk: OnDisk) {
        self.said().there.get_mut(&id).unwrap().1 = on_disk;
    }

    /// There is none of `id` for this computer.
    pub fn has_none(&self, id: RuntimeId) {
        self.said().there.remove(&id);
    }

    /// From now on a fetch ends like this.
    pub fn ends(&self, ends: FetchEnd) {
        self.said().ends = ends;
    }

    /// Holds every fetch when half of it is here, until [`Self::go_on`] or until it is given up.
    pub fn hold(&self) {
        self.said().is_held = true;
    }

    pub fn go_on(&self) {
        self.said().is_held = false;
    }

    /// What was fetched since the last look.
    pub fn fetched(&self) -> Vec<RuntimeId> {
        std::mem::take(&mut self.said().fetched)
    }
}

impl PlayedRuntimes {
    fn play(&self, fetch: &RuntimeFetch) -> FetchEnd {
        let (id, until) = (fetch.id(), Instant::now() + PATIENCE);
        let bytes = {
            let mut said = self.said();
            said.fetched.push(id);
            said.there[&id].0.bytes
        };
        loop {
            if !fetch.goes_on(bytes / 2) {
                return FetchEnd::Stopped;
            }
            if !self.said().is_held {
                break;
            }
            assert!(Instant::now() < until, "nobody let the fetch go on");
            thread::sleep(Duration::from_millis(2));
        }
        let mut said = self.said();
        if said.ends == FetchEnd::There {
            said.there.get_mut(&id).unwrap().1 = OnDisk::Whole(bytes);
        }
        said.ends
    }
}

impl RuntimesPort for PlayedRuntimes {
    fn look(&self, id: RuntimeId) -> Option<(Declared, OnDisk)> {
        self.said().there.get(&id).cloned()
    }

    fn fetch(&self, fetch: RuntimeFetch) {
        let own = self.clone();
        thread::spawn(move || {
            let end = own.play(&fetch);
            fetch.ends(end);
        });
    }
}
