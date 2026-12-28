//! One process per data root, wherever its program lies and however the root is spelled.
//!
//! The first process holds a lock that belongs to the directory itself and that the system lets go of
//! when the process ends, so what a process that died left behind is never taken for a running one. Only
//! that process has a [`RootOwnership`], which everything that writes the root or starts something on it
//! asks for. The lock is free once the last copy of it has gone. Where the file system of the root knows no
//! locks there is one beside the door, for a process with a window as for one without. Only where none can be
//! kept there either is the open door what tells that the place is taken.
//!
//! A later process finds the lock held, brings its launch through a door only this user can open, and
//! waits until the first has acted on it. A launch that arrives while the first one quits is not lost with
//! it: it waits until the place is free and is the first process then. One the first process does not
//! answer in time stays with whoever brought it ([`PendingLaunch`]), under the id it had from the start:
//! it is acted on once, however late the answer comes, and not at all once whoever brought it has gone.
//!
//! The door is a socket in a folder of this user, outside the data root: clearing the data empties the
//! root, and a socket's path is short. Systems without such sockets have one on the loopback interface,
//! which only a launch that can read this user's note about it gets through. Beside it the first process
//! notes what it starts on the root, so that the next one ends what it left if it died. A note may get lost
//! or never be written, so what is started also carries the mark of the root ([`RootOwnership::mark`]).

use std::collections::VecDeque;
use std::fs::{File, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::crypto::{constant_time_eq, sha256};
use crate::fs_identity::{DirectoryIdentity, directory_identity};
use crate::process::{EndState, StartedProcess, end_left_behind, started_with};

#[cfg(any(not(unix), test))]
mod loopback;
#[cfg(test)]
mod tests;
#[cfg(unix)]
mod unix_socket;

#[cfg(not(unix))]
use loopback::LoopbackDoor as SystemDoor;
#[cfg(unix)]
use unix_socket::UnixSocketDoor as SystemDoor;

/// What a launch starts with: the application, and the version of what follows.
const GREETING: &[u8; 8] = b"cp-inst2";

/// The first process has acted on the launch.
const TAKEN: u8 = b'T';

/// The most a launch may take: more than a command line can hold.
const MAX_LAUNCH_BYTES: u32 = 8 * 1024 * 1024;

/// How long the first process waits for a launch to say what it wants.
const SPEAKS_WITHIN: Duration = Duration::from_secs(2);

/// How long a launch waits before it looks again whether the place is free, at first and at most.
const LOOK_AGAIN: Duration = Duration::from_millis(25);
const LOOK_AGAIN_AT_MOST: Duration = Duration::from_millis(400);

/// How long it listens for an answer before it looks for that. The end of a process closes its way to it,
/// unless one that process started has it open too.
const LISTENS_FOR: Duration = Duration::from_secs(1);

/// How many launches the first process remembers to have acted on.
const REMEMBERED: usize = 256;

/// What a later launch asks of the process that runs already.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HandedLaunch {
    /// The folder it was told to open, as it was named.
    pub workspace: Option<String>,
    /// The links it was opened with, in order.
    pub deep_links: Vec<String>,
}

/// A launch as it is brought: the same one is told by its id, however often it is.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Brought {
    id: String,
    launch: HandedLaunch,
}

/// An id no other launch on this computer has.
fn launch_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("{}-{now}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// What became of a launch.
#[derive(Debug)]
pub enum InstanceClaim {
    /// No other process runs on the data root.
    First(RunningInstance),
    /// The process that runs on it has acted on the launch.
    HandedOver,
    /// One runs on it and has not said yet that it acts on the launch.
    Unanswered(PendingLaunch),
}

/// Makes this process the one of the data root at `root`, or brings `launch` to the one that is. It
/// waits at most `within`: for a process that quits, or for one that is busy to take the launch. An error
/// says why the root cannot be told from another.
pub fn claim_instance(root: &Path, launch: &HandedLaunch, within: Duration) -> io::Result<InstanceClaim> {
    let (root, door) = door_of(root)?;
    let door = Arc::new(door);
    let brought = serde_json::to_vec(&Brought { id: launch_id(), launch: launch.clone() })?;
    if u32::try_from(brought.len()).is_ok_and(|bytes| bytes <= MAX_LAUNCH_BYTES) {
        Bringing { door, root, brought, stream: None, pause: LOOK_AGAIN }.go_on(within)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

/// Makes this process the one of the data root at `root` without taking launches, or says that another
/// one is. It brings that one nothing and does not wait.
pub fn claim_root(root: &Path) -> io::Result<Option<RootOwnership>> {
    let (root, door) = door_of(root)?;
    own(&Arc::new(door), &root)
}

fn own<D: Door>(door: &Arc<D>, root: &DirectoryIdentity) -> io::Result<Option<RootOwnership>> {
    Ok(match place(door)? {
        Place::Free(hold) => Some(RootOwnership::new(door.as_ref(), root, hold)),
        Place::Held => None,
    })
}

fn door_of(root: &Path) -> io::Result<(DirectoryIdentity, SystemDoor)> {
    let root = directory_identity(root)?;
    let door = SystemDoor::of(&root.canonical, &name_of(&root))?;
    Ok((root, door))
}

/// One directory has one name here, whichever path led to it.
fn name_of(root: &DirectoryIdentity) -> String {
    let mut name = sha256(format!("{}:{}", root.device, root.inode).as_bytes()).to_hex();
    name.truncate(32);
    name
}

/// How the processes of one data root find each other.
trait Door: Send + Sync + 'static {
    type Listener: Send + 'static;
    type Stream: Read + Write + Send + 'static;

    /// What the first process locks. `None`: there is nowhere to keep a lock, as on a file system
    /// without any.
    fn lock_target(&self) -> io::Result<Option<File>>;
    /// What it locks beside the door for a root that cannot be locked.
    fn stand_in(&self) -> Option<File> {
        None
    }
    /// Opens the door, in the place of one that a process that died left. Returns what a launch has to
    /// know to get through it.
    fn open(&self) -> io::Result<(Self::Listener, Vec<u8>)>;
    fn accept(listener: &Self::Listener) -> io::Result<Self::Stream>;
    /// Knocks, and returns what the launch knows about the door.
    fn knock(&self) -> io::Result<(Self::Stream, Vec<u8>)>;
    /// How long one read or write of `stream` may take.
    fn limit(stream: &Self::Stream, within: Duration) -> io::Result<()>;
    /// From now on no read or write of `stream` waits.
    fn never_wait(stream: &Self::Stream) -> io::Result<()>;
    /// Takes the door away.
    fn remove(&self);
    /// Where the first process notes what it starts, a file only this user reads.
    fn notes(&self) -> io::Result<PathBuf>;
}

/// Whether the place of a data root is free.
enum Place {
    /// This process has it now, for as long as it keeps this.
    Free(Hold),
    Held,
}

/// What tells every other process that a place is taken: always either a held lock or an open
/// listening door, never neither.
enum Hold {
    #[allow(dead_code)]
    Lock(Locked),
    /// The file system of the root knows no locks, so the stand-in lock beside the door holds it.
    Beside { door: Option<Arc<OpenDoor>>, _lock: Locked },
    /// Neither lock can be kept; the open listening door itself holds the place.
    Door(Arc<OpenDoor>),
}

/// A lock this process has. The system lets go of it with the process, and it goes with this: a program that
/// is just being started has a copy of the file until it runs, and would keep it that long.
struct Locked(File);

impl Drop for Locked {
    fn drop(&mut self) {
        self.0.unlock().ok();
    }
}

/// Locks `file`; `None` when another process has.
fn locked(file: File) -> io::Result<Option<Locked>> {
    match file.try_lock() {
        Ok(()) => Ok(Some(Locked(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn place<D: Door>(door: &Arc<D>) -> io::Result<Place> {
    if let Some(Ok(lock)) = door.lock_target()?.map(locked) {
        return Ok(lock.map_or(Place::Held, |lock| Place::Free(Hold::Lock(lock))));
    }
    let stand_in = match door.stand_in().map(locked) {
        Some(Ok(None)) => return Ok(Place::Held),
        Some(Ok(Some(lock))) => Some(lock),
        Some(Err(_)) | None => None,
    };
    if door.knock().is_ok() {
        return Ok(Place::Held);
    }
    if let Some(lock) = stand_in {
        let door = OpenDoor::new(door).ok().map(Arc::new);
        return Ok(Place::Free(Hold::Beside { door, _lock: lock }));
    }
    match OpenDoor::new(door) {
        Ok(open) => Ok(Place::Free(Hold::Door(Arc::new(open)))),
        Err(error) => {
            if door.knock().is_ok() {
                Ok(Place::Held)
            } else {
                Err(error)
            }
        }
    }
}

// ── what only the first process has ─────────────────────────────────────────────────────────────

/// Proof that this process is the one of a data root. Only [`claim_instance`] and [`claim_root`] make one,
/// for the process that has the place, and no other process gets it before the last copy has gone.
#[derive(Clone)]
pub struct RootOwnership(Arc<Owned>);

struct Owned {
    root: DirectoryIdentity,
    notes: Option<PathBuf>,
    children: Mutex<Children>,
    _hold: Hold,
}

/// The processes noted beside the door.
struct Children {
    /// Of a process that had this place before. Nobody saw them end.
    left: Vec<StartedProcess>,
    own: Vec<StartedProcess>,
    /// The system was asked for those that nobody noted.
    asked: bool,
}

impl std::fmt::Debug for RootOwnership {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RootOwnership").field(&self.0.root.canonical).finish()
    }
}

impl RootOwnership {
    fn new(door: &impl Door, root: &DirectoryIdentity, hold: Hold) -> Self {
        let notes = door.notes().ok();
        let noted = notes.as_deref().and_then(|notes| std::fs::read(notes).ok());
        let left = noted.and_then(|noted| serde_json::from_slice(&noted).ok()).unwrap_or_default();
        let children = Mutex::new(Children { left, own: Vec::new(), asked: false });
        Self(Arc::new(Owned { root: root.clone(), notes, children, _hold: hold }))
    }

    /// The data root this is about, where the path it was claimed by led to then.
    pub fn directory(&self) -> &Path {
        &self.0.root.canonical
    }

    /// Whether `path` leads to the data root this is about.
    pub fn is_of(&self, path: &Path) -> bool {
        let Owned { root, .. } = &*self.0;
        directory_identity(path).is_ok_and(|other| (other.device, other.inode) == (root.device, root.inode))
    }

    /// What every process that is started on the data root carries on its command line, so that the next
    /// process finds it without a note. No other root has the same.
    pub fn mark(&self) -> String {
        format!("codepuppy-root:{}", name_of(&self.0.root))
    }

    /// Notes that this process started `pid` on the data root, as the leader of a tree of its own, so that
    /// the next process ends it should this one die before.
    pub fn child_started(&self, pid: u32) {
        let Some(started) = StartedProcess::of(pid) else { return };
        let mut children = lock(&self.0.children);
        children.own.push(started);
        self.note(&children);
    }

    /// Ends what a process that had this place before left running: each is asked to, and killed after
    /// `grace`. Where the system does not say within that time what runs, it is asked again the next time.
    pub fn end_left_behind(&self, grace: Duration) -> EndState {
        self.end_those_of(grace, || started_with(&self.mark()))
    }

    /// The same, where `look` finds those that carry the mark, or does not say.
    fn end_those_of(&self, grace: Duration, mut look: impl FnMut() -> Option<Vec<StartedProcess>>) -> EndState {
        // Whoever asks meanwhile waits: until they have gone nothing may start in their place.
        let mut children = lock(&self.0.children);
        let Children { left, asked, .. } = &mut *children;
        let until = Instant::now() + grace;
        // Once: whatever is started from now on is this process's.
        while !*asked {
            if let Some(mut found) = look() {
                *asked = true;
                left.retain(|noted| found.iter().all(|found| found.pid() != noted.pid()));
                left.append(&mut found);
            } else if Instant::now() >= until {
                break;
            } else {
                std::thread::sleep(LOOK_AGAIN);
            }
        }
        let found = if children.asked { EndState::Ended } else { EndState::Unknown };
        if children.left.is_empty() {
            return found;
        }
        let noted = end_left_behind(&children.left, grace);
        if noted == EndState::Ended {
            children.left.clear();
            self.note(&children);
        }
        found.and(noted)
    }

    /// Without the note the next process finds a child by its mark.
    fn note(&self, Children { left, own, .. }: &Children) {
        let Some(notes) = &self.0.notes else { return };
        let noted: Vec<_> = left.iter().chain(own).collect();
        let Ok(noted) = serde_json::to_vec(&noted) else { return };
        // In one step, so that a process that dies meanwhile leaves the note it had.
        let next = notes.with_extension("next");
        if std::fs::write(&next, noted).is_ok() {
            std::fs::rename(&next, notes).ok();
        }
    }
}

// ── bringing a launch ───────────────────────────────────────────────────────────────────────────

/// A launch whose data root another process holds that has not said yet that it acts on it.
pub struct PendingLaunch(Box<dyn Pending>);

trait Pending: Send {
    fn go_on(self: Box<Self>, within: Duration) -> io::Result<InstanceClaim>;
}

impl std::fmt::Debug for PendingLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PendingLaunch")
    }
}

impl PendingLaunch {
    /// Goes on with the same launch for at most `within`: until the process that runs says that it acts on
    /// it, or has let go of the place, which is this process's then.
    pub fn go_on(self, within: Duration) -> io::Result<InstanceClaim> {
        self.0.go_on(within)
    }
}

/// A launch on its way to the process that has the place.
struct Bringing<D: Door> {
    door: Arc<D>,
    root: DirectoryIdentity,
    /// What it says once it is through the door.
    brought: Vec<u8>,
    /// Its way to the process, while there is one. It stays open however long the answer takes.
    stream: Option<Speaking<D::Stream>>,
    /// How long it waits before the next look.
    pause: Duration,
}

/// A launch that got through the door.
struct Speaking<S> {
    stream: S,
    says: Vec<u8>,
    said: usize,
}

/// What a launch heard.
enum Heard {
    Taken,
    Nothing,
    /// The process does not listen any more. It has not acted on the launch.
    Gone,
}

impl<D: Door> Pending for Bringing<D> {
    fn go_on(self: Box<Self>, within: Duration) -> io::Result<InstanceClaim> {
        (*self).go_on(within)
    }
}

impl<D: Door> Bringing<D> {
    fn go_on(mut self, within: Duration) -> io::Result<InstanceClaim> {
        let deadline = Instant::now() + within;
        loop {
            if let Place::Free(hold) = place(&self.door)? {
                // The process that had it may have acted on the launch just before it went.
                let answered = self.stream.as_mut().map(|speaking| speaking.hear::<D>(Instant::now()));
                if matches!(answered, Some(Heard::Taken)) {
                    return Ok(InstanceClaim::HandedOver);
                }
                return Ok(InstanceClaim::First(RunningInstance::open(&self.door, &self.root, hold)));
            }
            if self.stream.is_none() {
                self.stream = self.knock().ok();
            }
            let listens_until = deadline.min(Instant::now() + LISTENS_FOR);
            let heard = self.stream.as_mut().map(|speaking| speaking.hear::<D>(listens_until));
            match heard {
                Some(Heard::Taken) => return Ok(InstanceClaim::HandedOver),
                Some(Heard::Gone) => self.stream = None,
                Some(Heard::Nothing) | None => {}
            }
            if Instant::now() >= deadline {
                return Ok(InstanceClaim::Unanswered(PendingLaunch(Box::new(self))));
            }
            if self.stream.is_none() {
                std::thread::sleep(self.pause);
                self.pause = (self.pause * 2).min(LOOK_AGAIN_AT_MOST);
            }
        }
    }

    fn knock(&self) -> io::Result<Speaking<D::Stream>> {
        let (stream, secret) = self.door.knock()?;
        let bytes = u32::try_from(self.brought.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let says = [GREETING.as_slice(), &secret, &bytes.to_be_bytes(), &self.brought].concat();
        Ok(Speaking { stream, says, said: 0 })
    }
}

impl<S: Read + Write> Speaking<S> {
    /// Says what is not said yet and waits for the answer, until `deadline`.
    fn hear<D: Door<Stream = S>>(&mut self, deadline: Instant) -> Heard {
        // macOS refuses this for a stream whose other end has gone; neither waits there anyway.
        D::limit(&self.stream, deadline.saturating_duration_since(Instant::now()).max(LOOK_AGAIN)).ok();
        loop {
            // A process that stands still lets only as much in as the system keeps for it.
            let left = self.says.get(self.said..).unwrap_or_default();
            let (speaks, mut answer) = (!left.is_empty(), [0]);
            let moved = if speaks { self.stream.write(left) } else { self.stream.read(&mut answer) };
            match moved {
                Ok(0) => return Heard::Gone,
                Ok(said) if speaks => self.said += said,
                Ok(_) => return if answer == [TAKEN] { Heard::Taken } else { Heard::Gone },
                Err(error) => match error.kind() {
                    io::ErrorKind::Interrupted => {}
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => return Heard::Nothing,
                    _ => return Heard::Gone,
                },
            }
        }
    }
}

// ── the first process ───────────────────────────────────────────────────────────────────────────

/// The place of this process as the one of its data root, and the launches that reach it there. There is
/// one for each claim. The place is held until this and every copy of its [`RootOwnership`] is dropped or
/// the process ends, also once no launch is taken any more.
pub struct RunningInstance {
    ownership: RootOwnership,
    inbox: Arc<Inbox>,
    /// While launches are taken. Where nothing can be locked the ownership has the door as well.
    door: Mutex<Option<Arc<OpenDoor>>>,
}

impl std::fmt::Debug for RunningInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunningInstance").field("open", &lock(&self.door).is_some()).finish_non_exhaustive()
    }
}

impl RunningInstance {
    /// The place is this process's, whether it can open a door or not. Without one a later launch waits
    /// for the end of this process.
    fn open<D: Door>(door: &Arc<D>, root: &DirectoryIdentity, hold: Hold) -> Self {
        let open = match &hold {
            Hold::Lock(_) => OpenDoor::new(door).ok().map(Arc::new),
            Hold::Beside { door, .. } => door.clone(),
            Hold::Door(door) => Some(Arc::clone(door)),
        };
        let inbox = open.as_ref().map_or_else(Arc::default, |open| Arc::clone(&open.inbox));
        Self { ownership: RootOwnership::new(door.as_ref(), root, hold), inbox, door: Mutex::new(open) }
    }

    /// The proof that this process is the one of its data root.
    pub const fn ownership(&self) -> &RootOwnership {
        &self.ownership
    }

    /// Has `wake` called, on any thread, when launches wait to be taken.
    pub fn on_launch(&self, wake: impl Fn() + Send + Sync + 'static) {
        let mut inbox = self.inbox.lock();
        let wake: Wake = Arc::new(wake);
        inbox.wake = Some(Arc::clone(&wake));
        let waits = !inbox.waiting.is_empty();
        drop(inbox);
        if waits {
            wake();
        }
    }

    /// The launches that arrived since, in order, except those whose bringer has gone: it gave up on them.
    /// It never waits for a launch.
    pub fn take_launches(&self) -> Vec<ArrivedLaunch> {
        let mut inbox = self.inbox.lock();
        let waiting = std::mem::take(&mut inbox.waiting);
        let mut arrived = Vec::new();
        for Waiting { id, launch, mut bringers } in waiting {
            bringers.retain_mut(|bringer| !bringer.has_gone());
            if !bringers.is_empty() {
                inbox.acting.push((id.clone(), bringers));
                let receipt = LaunchReceipt { id: Some(id), inbox: Arc::clone(&self.inbox) };
                arrived.push(ArrivedLaunch { launch, receipt });
            }
        }
        arrived
    }

    /// Takes no launch from now on. The place stays held, and with it the door where nothing else tells so: a
    /// launch waits for the end of this process rather than running beside it. Launches nobody took wait with it.
    pub fn close(&self) {
        let Some(door) = lock(&self.door).take() else { return };
        self.inbox.close();
        drop(door);
    }
}

impl Drop for RunningInstance {
    fn drop(&mut self) {
        self.close();
    }
}

/// A door that is open, and where the launches that come through it wait. It is shut and taken away with this.
struct OpenDoor {
    inbox: Arc<Inbox>,
    shut: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl OpenDoor {
    /// Opens `door`. Whoever opened one here before has gone.
    fn new<D: Door>(door: &Arc<D>) -> io::Result<Self> {
        let (listener, secret) = door.open()?;
        let inbox = Arc::new(Inbox::default());
        let reached = Arc::clone(&inbox);
        let answering = std::thread::Builder::new()
            .name(String::from("later-launches"))
            .spawn(move || answer_launches::<D>(&listener, &Arc::from(secret), &reached))
            .inspect_err(|_| door.remove())?;
        let door = Arc::clone(door);
        let shut = move || {
            // The thread waits for a launch; this is the last one. Nobody waits for a thread that cannot
            // be reached: it holds nothing the next process needs.
            if door.knock().is_ok() {
                answering.join().ok();
            }
            door.remove();
        };
        Ok(Self { inbox, shut: Some(Box::new(shut)) })
    }
}

impl Drop for OpenDoor {
    fn drop(&mut self) {
        self.inbox.lock().shut = true;
        if let Some(shut) = self.shut.take() {
            shut();
        }
    }
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// A launch the first process took.
#[derive(Debug)]
pub struct ArrivedLaunch {
    pub launch: HandedLaunch,
    pub receipt: LaunchReceipt,
}

/// What whoever brought a launch waits for. It hears nothing when this goes unused, as with a process that
/// dies: the launch is still its own then.
pub struct LaunchReceipt {
    id: Option<String>,
    inbox: Arc<Inbox>,
}

impl std::fmt::Debug for LaunchReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LaunchReceipt")
    }
}

impl LaunchReceipt {
    /// The launch was acted on.
    pub fn acted(mut self) {
        if let Some(id) = self.id.take() {
            self.inbox.acted(id);
        }
    }
}

impl Drop for LaunchReceipt {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            self.inbox.lock().acting.retain(|(acting, _)| acting != id);
        }
    }
}

/// Whoever brought a launch, at the other end of the door. It says nothing after its launch.
trait Bringer: Send {
    fn has_gone(&mut self) -> bool;
    fn hears_that_it_was_acted_on(&mut self);
}

impl<S: Read + Write + Send> Bringer for S {
    fn has_gone(&mut self) -> bool {
        match self.read(&mut [0]) {
            Ok(said) => said == 0,
            Err(error) => !matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted),
        }
    }

    fn hears_that_it_was_acted_on(&mut self) {
        self.write_all(&[TAKEN]).ok();
    }
}

type Bringers = Vec<Box<dyn Bringer>>;

/// A launch nobody took yet.
struct Waiting {
    id: String,
    launch: HandedLaunch,
    bringers: Bringers,
}

#[derive(Default)]
struct Launches {
    waiting: VecDeque<Waiting>,
    /// The launches somebody acts on right now.
    acting: Vec<(String, Bringers)>,
    /// The ids of the launches that were acted on last, oldest first.
    acted: VecDeque<String>,
    /// None is taken any more.
    closed: bool,
    /// The door is on its way out as well.
    shut: bool,
    wake: Option<Wake>,
}

/// Where launches wait between the threads that receive them and the one that acts on them.
#[derive(Default)]
struct Inbox(Mutex<Launches>);

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Launches> {
        lock(&self.0)
    }

    /// Leaves a launch here unless it is here already or was acted on. Returns what wakes whoever takes it.
    /// None is taken here any more once this is closed.
    fn offer(&self, Brought { id, launch }: Brought, mut bringer: Box<dyn Bringer>) -> Option<Wake> {
        let mut launches = self.lock();
        if launches.acted.contains(&id) {
            bringer.hears_that_it_was_acted_on();
            return None;
        }
        if let Some((_, bringers)) = launches.acting.iter_mut().find(|(acting, _)| *acting == id) {
            bringers.push(bringer);
            return None;
        }
        if launches.closed {
            return None;
        }
        match launches.waiting.iter_mut().find(|waiting| waiting.id == id) {
            Some(waiting) => waiting.bringers.push(bringer),
            None => launches.waiting.push_back(Waiting { id, launch, bringers: vec![bringer] }),
        }
        launches.wake.clone()
    }

    fn acted(&self, id: String) {
        let mut launches = self.lock();
        for (_, mut bringers) in launches.acting.extract_if(.., |(acting, _)| *acting == id) {
            bringers.iter_mut().for_each(|bringer| bringer.hears_that_it_was_acted_on());
        }
        if launches.acted.len() == REMEMBERED {
            launches.acted.pop_front();
        }
        launches.acted.push_back(id);
    }

    /// Gives back what waits.
    fn close(&self) {
        let mut launches = self.lock();
        launches.closed = true;
        launches.wake = None;
        launches.waiting.clear();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets launches in until the door is shut. Each has a thread of its own, so none holds up another.
fn answer_launches<D: Door>(listener: &D::Listener, secret: &Arc<[u8]>, inbox: &Arc<Inbox>) {
    loop {
        let stream = D::accept(listener);
        if inbox.lock().shut {
            return;
        }
        let Ok(stream) = stream else {
            std::thread::sleep(LOOK_AGAIN);
            continue;
        };
        let (secret, inbox) = (Arc::clone(secret), Arc::clone(inbox));
        // A launch no thread can be had for finds the door shut and knocks again.
        let answering = std::thread::Builder::new().name(String::from("later-launch"));
        answering.spawn(move || answer_launch::<D>(stream, &secret, &inbox)).ok();
    }
}

fn answer_launch<D: Door>(mut stream: D::Stream, secret: &[u8], inbox: &Inbox) -> Option<()> {
    // macOS refuses this for a stream whose other end has gone. What it said is still there, and reading it
    // does not wait.
    D::limit(&stream, SPEAKS_WITHIN).ok();
    let brought = read_launch(&mut stream, secret).ok()?;
    D::never_wait(&stream).ok()?;
    let wake = inbox.offer(brought, Box::new(stream))?;
    wake();
    Some(())
}

fn read_launch(stream: &mut impl Read, secret: &[u8]) -> io::Result<Brought> {
    let refused = || io::Error::from(io::ErrorKind::InvalidData);
    let mut greeting = vec![0; GREETING.len() + secret.len()];
    stream.read_exact(&mut greeting)?;
    if !constant_time_eq(&greeting, &[GREETING.as_slice(), secret].concat()) {
        return Err(refused());
    }
    let mut bytes = [0; 4];
    stream.read_exact(&mut bytes)?;
    let bytes = u32::from_be_bytes(bytes);
    if bytes > MAX_LAUNCH_BYTES {
        return Err(refused());
    }
    let mut said = Vec::new();
    stream.take(u64::from(bytes)).read_to_end(&mut said)?;
    Ok(serde_json::from_slice(&said)?)
}
