//! One process per data root, wherever its program lies and however the root is spelled.
//!
//! The first process holds a lock that belongs to the directory itself and that the system lets go of
//! when the process ends, so what a process that died left behind is never taken for a running one. A
//! later one finds it held, brings its launch through a door only this user can open, and waits until
//! the first has taken it. A launch that arrives while the first one quits is not lost with it: it
//! waits until the place is free and is the first process then.
//!
//! The door is a socket in a folder of this user, outside the data root: clearing the data empties the
//! root, and a socket's path is short. Systems without such sockets have one on the loopback interface,
//! which only a launch that can read this user's note about it gets through.

use std::collections::VecDeque;
use std::fs::{File, TryLockError};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::crypto::{constant_time_eq, sha256};
use crate::fs_identity::directory_identity;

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
const GREETING: &[u8; 8] = b"cp-inst1";

/// The first process has the launch, though nothing acted on it yet.
const RECEIVED: u8 = b'R';

/// The first process acts on the launch.
const TAKEN: u8 = b'T';

/// The most a launch may take: more than a command line can hold.
const MAX_LAUNCH_BYTES: u32 = 8 * 1024 * 1024;

/// How long the first process waits for a launch to say what it wants, and to hear the answer.
const SPEAKS_WITHIN: Duration = Duration::from_secs(2);

/// How long a launch waits before it looks again whether the place is free.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// What a later launch asks of the process that runs already.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HandedLaunch {
    /// The folder it was told to open, as it was named.
    pub workspace: Option<String>,
    /// The links it was opened with, in order.
    pub deep_links: Vec<String>,
}

/// What became of a launch.
#[derive(Debug)]
pub enum InstanceClaim {
    /// No other process runs on the data root.
    First(RunningInstance),
    /// The process that runs on it has the launch.
    HandedOver,
    /// One runs on it and does not answer, or this system cannot tell.
    Unanswered,
}

/// Makes this process the one of the data root at `root`, or brings `launch` to the one that is. It
/// waits at most `within`: for a process that quits, or for one that is busy to take the launch.
pub fn claim_instance(root: &Path, launch: &HandedLaunch, within: Duration) -> InstanceClaim {
    let claimed = directory_identity(root).and_then(|identity| {
        // One directory has one name here, whichever path led to it.
        let name = sha256(format!("{}:{}", identity.device, identity.inode).as_bytes()).to_hex();
        let door = SystemDoor::of(&identity.canonical, name.get(..32).unwrap_or(&name))?;
        claim_through(door, launch, within)
    });
    claimed.unwrap_or(InstanceClaim::Unanswered)
}

/// How the processes of one data root find each other.
trait Door: Send + 'static {
    type Listener: Send + 'static;
    type Stream: Read + Write + Send + 'static;

    /// What the first process locks.
    fn lock_target(&self) -> io::Result<File>;
    /// Opens the door, in the place of one that a process that died left. Returns what a launch has to
    /// know to get through it.
    fn open(&self) -> io::Result<(Self::Listener, Vec<u8>)>;
    fn accept(listener: &Self::Listener) -> io::Result<Self::Stream>;
    /// Knocks, and returns what the launch knows about the door.
    fn knock(&self) -> io::Result<(Self::Stream, Vec<u8>)>;
    /// How long one read or write of `stream` may take.
    fn limit(stream: &Self::Stream, within: Duration) -> io::Result<()>;
    /// Takes the door away.
    fn remove(&self);
}

/// Whether the place of a data root is free.
enum Place {
    /// This process has it now. `None`: the file system knows no locks and nobody answered.
    Free(Option<File>),
    Held,
}

fn place(door: &impl Door) -> io::Result<Place> {
    let target = door.lock_target()?;
    Ok(match target.try_lock() {
        Ok(()) => Place::Free(Some(target)),
        Err(TryLockError::WouldBlock) => Place::Held,
        Err(TryLockError::Error(_)) if door.knock().is_ok() => Place::Held,
        Err(TryLockError::Error(_)) => Place::Free(None),
    })
}

fn claim_through<D: Door>(door: D, launch: &HandedLaunch, within: Duration) -> io::Result<InstanceClaim> {
    let deadline = Instant::now() + within;
    loop {
        if let Place::Free(held) = place(&door)? {
            return RunningInstance::open(door, held).map(InstanceClaim::First);
        }
        if hand_over(&door, launch, deadline) {
            return Ok(InstanceClaim::HandedOver);
        }
        if Instant::now() >= deadline {
            return Ok(InstanceClaim::Unanswered);
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// Brings `launch` to the process behind `door`, and says whether it has it. One that ends before it acted
/// on the launch does not have it. One that is still busy at `deadline` keeps it and acts on it then.
fn hand_over<D: Door>(door: &D, launch: &HandedLaunch, deadline: Instant) -> bool {
    let brought = || -> io::Result<D::Stream> {
        let (mut stream, secret) = door.knock()?;
        D::limit(&stream, SPEAKS_WITHIN)?;
        let said = serde_json::to_vec(launch)?;
        let bytes = u32::try_from(said.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        stream.write_all(&[GREETING.as_slice(), &secret, &bytes.to_be_bytes(), &said].concat())?;
        (answer(&mut stream)? == RECEIVED).then_some(stream).ok_or_else(|| io::ErrorKind::InvalidData.into())
    };
    let Ok(mut stream) = brought() else { return false };
    // macOS refuses this for a stream whose other end has gone; reading from one does not wait anyway.
    D::limit(&stream, deadline.saturating_duration_since(Instant::now()).max(LOOK_AGAIN)).ok();
    match answer(&mut stream) {
        Ok(answer) => answer == TAKEN,
        Err(error) => matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut),
    }
}

fn answer(stream: &mut impl Read) -> io::Result<u8> {
    let mut answer = [0];
    stream.read_exact(&mut answer)?;
    Ok(answer[0])
}

/// The place of this process as the one of its data root. It is held until this is dropped or the process
/// ends, also once no launch is taken any more.
pub struct RunningInstance {
    inbox: Arc<Inbox>,
    /// Shuts the door; gone once that was done.
    shut: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The lock, which the system lets go of with it.
    _place: Option<File>,
}

impl std::fmt::Debug for RunningInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunningInstance").field("open", &lock(&self.shut).is_some()).finish_non_exhaustive()
    }
}

impl RunningInstance {
    fn open<D: Door>(door: D, place: Option<File>) -> io::Result<Self> {
        let (listener, secret) = door.open()?;
        let inbox = Arc::new(Inbox::default());
        let reached = Arc::clone(&inbox);
        let answering = std::thread::Builder::new()
            .name(String::from("later-launches"))
            .spawn(move || answer_launches::<D>(&listener, &Arc::from(secret), &reached))
            .inspect_err(|_| door.remove())?;
        let shut = move || {
            // The thread waits for a launch; this is the last one. Nobody waits for a thread that cannot
            // be reached: it holds nothing the next process needs.
            if door.knock().is_ok() {
                answering.join().ok();
            }
            door.remove();
        };
        Ok(Self { inbox, shut: Mutex::new(Some(Box::new(shut))), _place: place })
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

    /// The launches that arrived since, in order. Whoever brought one hears that it was taken. It never
    /// waits for a launch.
    pub fn take_launches(&self) -> Vec<HandedLaunch> {
        let mut inbox = self.inbox.lock();
        let waiting = std::mem::take(&mut inbox.waiting);
        inbox.answering += waiting.len();
        let told = waiting.into_iter().map(|Waiting { launch, taken }| {
            taken.send(()).ok();
            launch
        });
        told.collect()
    }

    /// Takes no launch from now on, and takes the door away. The place stays held, so a launch waits for
    /// the end of this process rather than running beside it. Launches nobody took wait with it.
    pub fn close(&self) {
        let Some(shut) = lock(&self.shut).take() else { return };
        self.inbox.close();
        shut();
    }
}

impl Drop for RunningInstance {
    fn drop(&mut self) {
        self.close();
    }
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// A launch nobody acted on yet, and how to tell the thread that answers for it.
struct Waiting {
    launch: HandedLaunch,
    taken: Sender<()>,
}

#[derive(Default)]
struct Launches {
    waiting: VecDeque<Waiting>,
    /// Launches that were taken and whose bringer does not know yet.
    answering: usize,
    closed: bool,
    wake: Option<Wake>,
}

/// Where launches wait between the threads that receive them and the one that acts on them.
#[derive(Default)]
struct Inbox {
    launches: Mutex<Launches>,
    answered: Condvar,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Launches> {
        lock(&self.launches)
    }

    /// Leaves `launch` here. `None`: it is not taken here any more.
    fn offer(&self, launch: HandedLaunch) -> Option<(Receiver<()>, Option<Wake>)> {
        let mut launches = self.lock();
        if launches.closed {
            return None;
        }
        let (taken, told) = mpsc::channel();
        launches.waiting.push_back(Waiting { launch, taken });
        Some((told, launches.wake.clone()))
    }

    fn answered(&self) {
        let mut launches = self.lock();
        launches.answering = launches.answering.saturating_sub(1);
        self.answered.notify_all();
    }

    /// Gives back what waits, and lets the ones that were taken hear so before the process ends.
    fn close(&self) {
        let mut launches = self.lock();
        launches.closed = true;
        launches.wake = None;
        launches.waiting.clear();
        let unheard = |launches: &mut Launches| launches.answering > 0;
        drop(self.answered.wait_timeout_while(launches, SPEAKS_WITHIN, unheard));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets launches in until the inbox closes. Each has a thread of its own, so none holds up another.
fn answer_launches<D: Door>(listener: &D::Listener, secret: &Arc<[u8]>, inbox: &Arc<Inbox>) {
    loop {
        let stream = D::accept(listener);
        if inbox.lock().closed {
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
    D::limit(&stream, SPEAKS_WITHIN).ok()?;
    let launch = read_launch(&mut stream, secret).ok()?;
    let (told, wake) = inbox.offer(launch)?;
    // From here on it is this process that acts on the launch, whether its bringer still listens or not.
    stream.write_all(&[RECEIVED]).ok();
    if let Some(wake) = wake {
        wake();
    }
    told.recv().ok()?;
    stream.write_all(&[TAKEN]).ok();
    inbox.answered();
    Some(())
}

fn read_launch(stream: &mut impl Read, secret: &[u8]) -> io::Result<HandedLaunch> {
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
