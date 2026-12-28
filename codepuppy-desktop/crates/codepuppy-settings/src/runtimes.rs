//! The two parts the application does not come with, for their size: what converts documents, and what writes down
//! speech on this computer. They are fetched when something first needs them, or before that on the page 运行环境.
//! This says of each what is there, what is on its way and why it is not there (`runtimes-ipc.ts` of the released
//! client).

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// One of them, in the order of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuntimeId {
    /// 文档转换组件.
    Documents,
    /// 本地语音识别模型.
    Speech,
}

impl RuntimeId {
    pub const ALL: [Self; 2] = [Self::Documents, Self::Speech];
}

/// What this installation has fetched for one of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declared {
    pub version: String,
    /// How much is fetched.
    pub bytes: u64,
}

/// What of one lies on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnDisk {
    /// It could not be read, so nobody knows. That is neither that nothing is there nor that it is whole.
    Unread,
    /// Also where what is there is not the declared one, whatever its length.
    Nothing,
    /// An older version, and nothing of the declared one.
    Older(String),
    /// The declared one, which takes so many bytes.
    Whole(u64),
}

/// Why one was not fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RuntimeFailure {
    #[error("no server was reached")]
    Unreachable,
    #[error("no server answered in time")]
    TimedOut,
    #[error("the server answered {0}")]
    Refused(u16),
    #[error("what came is not what was declared")]
    OtherContent,
    #[error("it could not be read or written")]
    Disk,
    #[error("this installation does not declare it")]
    NotDeclared,
}

/// How a fetch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchEnd {
    /// It is there, and every byte of it was checked.
    There,
    /// It was given up, and nothing is left of it.
    Stopped,
    Failed(RuntimeFailure),
}

/// Where the two lie and are fetched from.
pub trait RuntimesPort: Send + Sync {
    /// The one for this computer, and what of it is there; `None` when there is none for it. It reads the disk.
    fn look(&self, id: RuntimeId) -> Option<(Declared, OnDisk)>;
    /// Comes back at once, and has the one `fetch` is of fetched and checked meanwhile.
    fn fetch(&self, fetch: RuntimeFetch);
    /// Drops any cached on-disk measurements (for example, when the data root is cleared).
    fn reset(&self) {}
    /// Stops any in-flight downloads belonging to this port and waits at most `wait` for their worker threads
    /// to finish. Returns whether every worker ended in time.
    fn stop_and_wait(&self, _wait: Duration) -> bool {
        self.reset();
        true
    }
}

/// Where one of them is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeState {
    /// There is none for this computer.
    Unsupported,
    Missing,
    /// This older version is there.
    Outdated(String),
    /// So many bytes are here.
    Fetching(u64),
    Failed(RuntimeFailure),
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeStatus {
    pub id: RuntimeId,
    pub state: RuntimeState,
    /// The one that is there or would be fetched; empty when there is none for this computer.
    pub version: String,
    /// What it takes on this computer once it is ready, before that how much is fetched.
    pub bytes: u64,
}

impl RuntimeStatus {
    /// How much of it is here while it is fetched.
    pub fn percent(&self) -> Option<u8> {
        let RuntimeState::Fetching(received) = self.state else { return None };
        let percent = received.min(self.bytes).saturating_mul(100).checked_div(self.bytes);
        u8::try_from(percent.unwrap_or_default()).ok()
    }
}

/// What is known of one of them.
#[derive(Default)]
struct Known {
    /// `None` until somebody looked.
    seen: Option<Option<(Declared, OnDisk)>>,
    fetch: Fetch,
}

#[derive(Default)]
enum Fetch {
    #[default]
    None,
    Running {
        received: u64,
        is_stopped: bool,
    },
    Failed(RuntimeFailure),
}

impl Known {
    fn status(&self, id: RuntimeId) -> Option<RuntimeStatus> {
        let Some((Declared { version, bytes }, on_disk)) = self.seen.clone()? else {
            return Some(RuntimeStatus { id, state: RuntimeState::Unsupported, version: String::new(), bytes: 0 });
        };
        let (state, bytes) = match (&self.fetch, on_disk) {
            (Fetch::Running { received, .. }, _) => (RuntimeState::Fetching(*received), bytes),
            // Something else that needed it had it brought since a fetch failed.
            (_, OnDisk::Whole(takes)) => (RuntimeState::Ready, takes),
            (Fetch::Failed(failure), _) => (RuntimeState::Failed(*failure), bytes),
            // The user is told that the disk was in the way, and can have it brought anew.
            (Fetch::None, OnDisk::Unread) => (RuntimeState::Failed(RuntimeFailure::Disk), bytes),
            (Fetch::None, OnDisk::Older(there)) => (RuntimeState::Outdated(there), bytes),
            (Fetch::None, OnDisk::Nothing) => (RuntimeState::Missing, bytes),
        };
        Some(RuntimeStatus { id, state, version, bytes })
    }
}

/// The two of one data root, and what is fetched of them now.
pub struct Runtimes {
    port: Arc<dyn RuntimesPort>,
    known: Mutex<BTreeMap<RuntimeId, Known>>,
    active: Mutex<usize>,
    idle: Condvar,
}

impl std::fmt::Debug for Runtimes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Runtimes").field(&self.statuses()).finish()
    }
}

impl Runtimes {
    pub fn new(port: Arc<dyn RuntimesPort>) -> Arc<Self> {
        Arc::new(Self { port, known: Mutex::default(), active: Mutex::new(0), idle: Condvar::new() })
    }

    fn known(&self) -> MutexGuard<'_, BTreeMap<RuntimeId, Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where each of them is, as far as somebody looked. It only reads the memory, so a page may ask with every
    /// frame.
    pub fn statuses(&self) -> Vec<RuntimeStatus> {
        self.known().iter().filter_map(|(id, known)| known.status(*id)).collect()
    }

    /// Looks what is there. On a lane: it reads the disk.
    pub fn look(&self) {
        RuntimeId::ALL.into_iter().for_each(|id| self.look_at(id));
    }

    fn look_at(&self, id: RuntimeId) {
        let seen = self.port.look(id);
        self.known().entry(id).or_default().seen = Some(seen);
    }

    /// The user wants `id`: it is on its way from now on. Comes back at once, and with `false` when there is nothing
    /// to fetch: it is on its way already or there, or nobody looked yet.
    pub fn fetch(self: &Arc<Self>, id: RuntimeId) -> bool {
        use RuntimeState::{Failed, Missing, Outdated};
        let mut all = self.known();
        let Some(known) = all.get_mut(&id) else { return false };
        if !known.status(id).is_some_and(|now| matches!(now.state, Missing | Outdated(_) | Failed(_))) {
            return false;
        }
        known.fetch = Fetch::Running { received: 0, is_stopped: false };
        *self.active.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        drop(all);
        self.port.fetch(RuntimeFetch { runtimes: Arc::clone(self), id });
        true
    }

    /// The user does not want `id` fetched any more. Returns whether it was on its way.
    pub fn stop(&self, id: RuntimeId) -> bool {
        let mut known = self.known();
        let Some(Known { fetch: Fetch::Running { is_stopped, .. }, .. }) = known.get_mut(&id) else { return false };
        *is_stopped = true;
        true
    }

    /// The application ends or clears its data root: gives up what is on its way and clears cached sizes.
    pub fn stop_all(&self) {
        RuntimeId::ALL.into_iter().for_each(|id| {
            self.stop(id);
        });
        self.port.reset();
    }

    /// Stops all fetches and waits at most `wait` for both the port's download workers and every
    /// [`RuntimeFetch`] thread to finish. Returns whether none is still running.
    pub fn stop_and_wait(&self, wait: Duration) -> bool {
        self.stop_all();
        let port_done = self.port.stop_and_wait(wait);
        let active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        let left = if port_done { wait } else { Duration::ZERO };
        let (active, _) =
            self.idle.wait_timeout_while(active, left, |count| *count > 0).unwrap_or_else(PoisonError::into_inner);
        let fetches_done = *active == 0;
        port_done && fetches_done
    }
}

/// One of the two on its way, for whoever fetches it. It is not any more when this is gone, however that came.
#[derive(Debug)]
pub struct RuntimeFetch {
    runtimes: Arc<Runtimes>,
    id: RuntimeId,
}

impl RuntimeFetch {
    pub const fn id(&self) -> RuntimeId {
        self.id
    }

    /// `now` bytes are here. Says whether to go on, so it is asked again and again also while no more arrive.
    pub fn goes_on(&self, now: u64) -> bool {
        let mut known = self.runtimes.known();
        let Some(Known { fetch: Fetch::Running { received, is_stopped }, .. }) = known.get_mut(&self.id) else {
            return false;
        };
        *received = now;
        !*is_stopped
    }

    /// It ended. Reads the disk when it is there.
    pub fn ends(self, end: FetchEnd) {
        if end == FetchEnd::There {
            self.runtimes.look_at(self.id);
        }
        if let (FetchEnd::Failed(failure), Some(known)) = (end, self.runtimes.known().get_mut(&self.id)) {
            known.fetch = Fetch::Failed(failure);
        }
    }
}

impl Drop for RuntimeFetch {
    fn drop(&mut self) {
        {
            let mut known = self.runtimes.known();
            if let Some(Known { fetch: fetch @ Fetch::Running { .. }, .. }) = known.get_mut(&self.id) {
                *fetch = Fetch::None;
            }
        }
        let mut active = self.runtimes.active.lock().unwrap_or_else(PoisonError::into_inner);
        *active = active.saturating_sub(1);
        self.runtimes.idle.notify_all();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../tests/unit/runtime_states.rs"]
mod tests;
