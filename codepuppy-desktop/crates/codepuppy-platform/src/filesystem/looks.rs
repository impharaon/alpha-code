//! The look at several folders at once, for whoever cannot wait for a disk that does not answer: a drive
//! that was unplugged, or a share whose server is gone. Nothing can take back a look that has begun.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_permissions::directory_fence::{DirectoryStat, DirectoryStatFailure};

use super::restat_directory;

type Found = Result<DirectoryStat, DirectoryStatFailure>;

/// What each of `folders` is now, in their order, all looked at beside each other. `None` for one that has not
/// answered `limit` after somebody first asked: a folder is looked at once at a time, so one that never answers
/// costs one thread and is waited for once.
pub fn restat_within(folders: &[&str], limit: Duration) -> Vec<Option<Found>> {
    static UNDER_WAY: Looks<Found> = Looks(Mutex::new(BTreeMap::new()));
    UNDER_WAY.at(folders, limit, restat_directory)
}

pub(super) struct Look<T> {
    began: Instant,
    found: Mutex<Option<T>>,
    answered: Condvar,
}

impl<T: Clone> Look<T> {
    /// What was found, unless that takes longer than `limit` from when the look began.
    pub(super) fn wait(&self, limit: Duration) -> Option<T> {
        let left = (self.began + limit).saturating_duration_since(Instant::now());
        let found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = self.answered.wait_timeout_while(found, left, |found| found.is_none());
        waited.unwrap_or_else(PoisonError::into_inner).0.clone()
    }
}

/// The looks under way, by what they look at.
pub(super) struct Looks<T: 'static>(pub(super) Mutex<BTreeMap<String, Arc<Look<T>>>>);

impl<T: Clone + Send + 'static> Looks<T> {
    fn at(&'static self, folders: &[&str], limit: Duration, look: fn(&str) -> T) -> Vec<Option<T>> {
        let begin = |folder: &&str| {
            let own = (*folder).to_owned();
            self.begin(folder, move || look(&own))
        };
        let begun: Vec<_> = folders.iter().map(begin).collect();
        begun.into_iter().map(|look| look?.wait(limit)).collect()
    }

    /// The look at `folder` that is under way, or a new one; `None` when there is no thread for it.
    pub(super) fn begin(
        &'static self,
        folder: &str,
        look_at: impl FnOnce() -> T + Send + 'static,
    ) -> Option<Arc<Look<T>>> {
        let mut under_way = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(look) = under_way.get(folder) {
            return Some(Arc::clone(look));
        }
        let look = Arc::new(Look { began: Instant::now(), found: Mutex::default(), answered: Condvar::new() });
        let (told, of) = (Arc::clone(&look), folder.to_owned());
        let work = move || {
            let found = look_at();
            // From here on the next one looks anew.
            self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(&of);
            *told.found.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
            told.answered.notify_all();
        };
        thread::Builder::new().name("folder-look".into()).spawn(work).ok()?;
        under_way.insert(folder.to_owned(), Arc::clone(&look));
        Some(look)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const LIMIT: Duration = Duration::from_millis(300);

    /// Folders whose drive never answers keep neither the others nor whoever asks: they are waited for
    /// together, once, and looked at by one thread each however often they are asked for.
    #[test]
    fn folders_that_never_answer_are_waited_for_together_and_once() {
        static LOOKS: Looks<Found> = Looks(Mutex::new(BTreeMap::new()));
        static BEGUN: AtomicUsize = AtomicUsize::new(0);
        fn look(folder: &str) -> Found {
            if folder.starts_with("/gone") {
                BEGUN.fetch_add(1, Ordering::SeqCst);
                loop {
                    thread::park();
                }
            }
            restat_directory(folder)
        }
        let asked = ["/gone/one", "/", "/gone/two", "/missing/three"];
        let answers = |found: Vec<Option<Found>>| {
            let real = found[1].clone().unwrap().unwrap();
            assert_eq!(real.canonical_dir.as_str(), "/");
            assert_eq!(found[3], Some(Err(DirectoryStatFailure::Missing)));
            assert_eq!((&found[0], &found[2]), (&None, &None));
        };
        let began = Instant::now();
        answers(LOOKS.at(&asked, LIMIT, look));
        let first = began.elapsed();
        assert!(first >= LIMIT && first < LIMIT * 2, "{first:?}");
        answers(LOOKS.at(&asked, LIMIT, look));
        assert!(began.elapsed() < first + LIMIT, "they are waited for again");
        assert_eq!(BEGUN.load(Ordering::SeqCst), 2);
        assert_eq!(LOOKS.0.lock().unwrap().len(), 2, "one that answered is looked at anew");
    }
}
