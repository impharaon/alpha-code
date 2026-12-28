#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use super::loopback::LoopbackDoor;
use super::*;

/// Longer than any answer takes here.
const LONG: Duration = Duration::from_secs(20);

/// Long enough to look a few times.
const SHORT: Duration = Duration::from_millis(200);

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("cp-one-{name}-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(path.join("cp")).unwrap();
        Self(path)
    }

    fn root(&self) -> PathBuf {
        self.0.join("cp")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn link(text: &str) -> HandedLaunch {
    HandedLaunch { workspace: None, deep_links: vec![text.to_owned()] }
}

fn first(claim: InstanceClaim) -> RunningInstance {
    match claim {
        InstanceClaim::First(instance) => instance,
        other => panic!("another process is there: {other:?}"),
    }
}

fn claim(root: &Path, launch: &HandedLaunch, within: Duration) -> InstanceClaim {
    claim_instance(root, launch, within).unwrap()
}

fn unanswered(claim: InstanceClaim) -> PendingLaunch {
    match claim {
        InstanceClaim::Unanswered(pending) => pending,
        other => panic!("it was answered: {other:?}"),
    }
}

/// Acts on what has arrived.
fn act(instance: &RunningInstance) -> Vec<HandedLaunch> {
    let acts = |ArrivedLaunch { launch, receipt }| {
        receipt.acted();
        launch
    };
    instance.take_launches().into_iter().map(acts).collect()
}

/// Acts on what arrives next.
fn next(instance: &RunningInstance) -> Vec<HandedLaunch> {
    let deadline = Instant::now() + LONG;
    loop {
        let launches = act(instance);
        if !launches.is_empty() {
            return launches;
        }
        assert!(Instant::now() < deadline, "no launch arrived");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Every way to write the same directory reaches the process that runs on it, with everything the launch
/// asked for; another directory has a process of its own.
#[test]
fn a_directory_has_one_process_however_it_is_spelled() {
    let scratch = Scratch::new("spelled");
    let root = scratch.root();
    let instance = first(claim(&root, &HandedLaunch::default(), LONG));
    let mut spellings = vec![root.clone(), root.join(""), root.join("../cp"), scratch.0.join(".//cp//")];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&root, scratch.0.join("cp-link")).unwrap();
        spellings.push(scratch.0.join("cp-link"));
        spellings.push(scratch.0.join("cp-link/"));
    }
    for spelled in spellings {
        let launch = HandedLaunch {
            workspace: Some(String::from("/项目/一")),
            deep_links: vec![format!("codepuppy://chat?prompt={}", spelled.display()), String::from("codepuppy://two")],
        };
        std::thread::scope(|scope| {
            let second = scope.spawn(|| claim(&spelled, &launch, LONG));
            assert_eq!(next(&instance), std::slice::from_ref(&launch), "{spelled:?}");
            assert!(matches!(second.join().unwrap(), InstanceClaim::HandedOver), "{spelled:?}");
        });
    }

    let other = Scratch::new("other");
    let beside = first(claim(&other.root(), &link("codepuppy://beside"), LONG));
    assert!(instance.take_launches().is_empty() && beside.take_launches().is_empty());
}

/// Brings `launch` to the process behind `door`.
fn through<D: Door>(door: D, launch: &HandedLaunch, within: Duration) -> InstanceClaim {
    let brought = serde_json::to_vec(&Brought { id: launch_id(), launch: launch.clone() }).unwrap();
    let root = directory_identity(&std::env::temp_dir()).unwrap();
    Bringing { door: Arc::new(door), root, brought, stream: None, pause: LOOK_AGAIN }.go_on(within).unwrap()
}

/// What a process answers on `stream`; an error when it hangs up.
fn answer(stream: &mut impl Read) -> io::Result<u8> {
    let mut answer = [0];
    stream.read_exact(&mut answer)?;
    Ok(answer[0])
}

/// What holds for a door of either kind. `door` opens the same one each time.
fn holds_for<D: Door>(door: impl Fn() -> D + Sync, left_behind: impl Fn(&D)) {
    let claim = |launch: &HandedLaunch, within| through(door(), launch, within);

    // A process that died took its lock with it and left its door.
    left_behind(&door());
    let instance = first(claim(&HandedLaunch::default(), LONG));

    // The bringer hears that its launch was acted on, not that it arrived and not that it was taken. One that
    // was taken for nothing is brought again.
    let (woken, wakes) = mpsc::channel();
    instance.on_launch(move || woken.send(()).unwrap());
    let pending = unanswered(claim(&link("codepuppy://one"), SHORT));
    wakes.recv_timeout(LONG).expect("nobody is told that a launch waits");
    let taken = instance.take_launches();
    assert_eq!(taken.iter().map(|taken| &taken.launch).collect::<Vec<_>>(), [&link("codepuppy://one")]);
    let pending = unanswered(pending.go_on(SHORT).unwrap());
    drop(taken);
    std::thread::scope(|scope| {
        let second = scope.spawn(|| pending.go_on(LONG).unwrap());
        assert_eq!(next(&instance), [link("codepuppy://one")]);
        assert!(matches!(second.join().unwrap(), InstanceClaim::HandedOver));
    });

    // Whoever gave up on a launch takes it along.
    let given_up = unanswered(claim(&link("codepuppy://given-up"), SHORT));
    drop(given_up);
    let gone = || instance.inbox.lock().waiting.iter_mut().all(|waiting| waiting.bringers[0].has_gone());
    let deadline = Instant::now() + LONG;
    while !gone() {
        assert!(Instant::now() < deadline, "it is still there");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!instance.inbox.lock().waiting.is_empty() && act(&instance).is_empty(), "nobody wants it any more");
    while wakes.try_recv().is_ok() {}

    // One that is busy has the launch and is told of it again when it can be. Its bringer does not count on
    // it before it acts, and hears of it whenever that is.
    let pending = unanswered(claim(&link("codepuppy://busy"), SHORT));
    let (woken, wakes) = mpsc::channel();
    instance.on_launch(move || woken.send(()).unwrap());
    wakes.try_recv().expect("a launch that waited already is told as well");
    let pending = unanswered(pending.go_on(SHORT).unwrap());
    assert_eq!(act(&instance), [link("codepuppy://busy")]);
    assert!(matches!(pending.go_on(LONG).unwrap(), InstanceClaim::HandedOver));

    // The same launch on another way is the same launch, before it is taken and after.
    let brought = Brought { id: launch_id(), launch: link("codepuppy://again") };
    let bring = |brought: &Brought| {
        let (mut stream, secret) = door().knock().unwrap();
        let said = serde_json::to_vec(brought).unwrap();
        let bytes = u32::try_from(said.len()).unwrap().to_be_bytes();
        stream.write_all(&[GREETING.as_slice(), &secret, &bytes, &said].concat()).unwrap();
        stream
    };
    let mut ways = [bring(&brought), bring(&brought)];
    let bringers = || instance.inbox.lock().waiting.iter().map(|waiting| waiting.bringers.len()).sum::<usize>();
    let deadline = Instant::now() + LONG;
    while bringers() < 2 {
        assert!(Instant::now() < deadline, "the launch did not arrive on both ways");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(act(&instance), [link("codepuppy://again")], "it acts once");
    for way in &mut ways {
        assert_eq!(answer(way).unwrap(), TAKEN);
    }
    let mut later = bring(&brought);
    let nobody_waits = || {
        let deadline = Instant::now() + SHORT;
        while Instant::now() < deadline {
            assert!(instance.take_launches().is_empty(), "it acts a second time");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    nobody_waits();
    assert_eq!(answer(&mut later).unwrap(), TAKEN, "it was taken already");
    while wakes.try_recv().is_ok() {}

    // Who only knocks, or says something else, changes nothing.
    drop(door().knock().unwrap());
    let (mut stream, secret) = door().knock().unwrap();
    stream.write_all(&[b"cp-inst1", secret.as_slice(), &2_u32.to_be_bytes(), b"{}"].concat()).unwrap();
    assert!(answer(&mut stream).is_err(), "another version is not understood");
    let (mut stream, secret) = door().knock().unwrap();
    stream.write_all(&[GREETING.as_slice(), &secret, &u32::MAX.to_be_bytes()].concat()).unwrap();
    assert!(answer(&mut stream).is_err(), "nobody waits for four gigabytes");
    assert!(instance.take_launches().is_empty());

    // While it quits nobody takes its place, and a launch it did not act on is not lost with it.
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| claim(&link("codepuppy://late"), LONG));
        wakes.recv_timeout(LONG).unwrap();
        instance.close();
        assert!(door().knock().is_err(), "its door is gone");
        unanswered(claim(&HandedLaunch::default(), SHORT));
        assert!(!waiting.is_finished(), "it ran beside the one that quits");
        drop(instance);
        first(waiting.join().unwrap());
    });
    assert!(door().knock().is_err(), "the last one leaves no door");
}

#[cfg(unix)]
#[test]
fn a_socket_brings_a_launch_to_the_process_that_acts_on_it() {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::os::unix::net::UnixListener;

    use super::unix_socket::UnixSocketDoor;

    let scratch = Scratch::new("socket");
    let root = scratch.root();
    let door = || UnixSocketDoor::of(&root, &format!("test-{}", std::process::id())).unwrap();
    holds_for(door, |door| {
        door.ready().unwrap();
        drop(UnixListener::bind(door.socket()).unwrap());
        // A process another test starts at this very moment may have it open for a while.
        while door.knock().is_ok() {
            door.remove();
            drop(UnixListener::bind(door.socket()).unwrap());
        }
        assert!(std::fs::symlink_metadata(door.socket()).unwrap().file_type().is_socket());
        assert_eq!(door.knock().unwrap_err().kind(), io::ErrorKind::ConnectionRefused);
        let folder = std::fs::metadata(door.socket().parent().unwrap()).unwrap();
        assert_eq!(folder.permissions().mode() & 0o777, 0o700, "nobody else reaches it");
    });
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "the data root holds nothing of it");
}

#[test]
fn a_port_brings_a_launch_to_the_process_that_acts_on_it() {
    let scratch = Scratch::new("port");
    let door = || LoopbackDoor::within(&scratch.0.join("doors"), "test");
    holds_for(door, |door| {
        door.ready().unwrap();
        std::fs::write(door.note(), "1 left-by-a-process-that-died").unwrap();
    });
}

/// Any program on this computer can reach a port; only one that read the note is heard.
#[test]
fn a_port_opens_to_nobody_who_does_not_know_its_secret() {
    let scratch = Scratch::new("secret");
    let door = || LoopbackDoor::within(&scratch.0.join("doors"), "test");
    let instance = first(through(door(), &HandedLaunch::default(), LONG));
    let (mut stream, secret) = door().knock().unwrap();
    let said = serde_json::to_vec(&link("codepuppy://forged")).unwrap();
    let bytes = u32::try_from(said.len()).unwrap().to_be_bytes();
    let guessed = vec![b'0'; secret.len()];
    stream.write_all(&[GREETING.as_slice(), &guessed, &bytes, &said].concat()).unwrap();
    assert!(answer(&mut stream).is_err());
    assert!(instance.take_launches().is_empty());
    assert!(!format!("{instance:?}").contains(std::str::from_utf8(&secret).unwrap()));
}

/// A root nobody can tell from another is no one's: it says why, at once, and that is neither a process
/// that does not answer nor a place without locks.
#[test]
fn a_root_that_cannot_be_told_from_another_says_why() {
    let scratch = Scratch::new("missing");
    let started = Instant::now();
    let nowhere = scratch.0.join("nowhere");
    let refused = claim_instance(&nowhere, &HandedLaunch::default(), LONG).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::NotFound);
    assert_eq!(claim_root(&nowhere).unwrap_err().kind(), io::ErrorKind::NotFound);
    let file = scratch.0.join("file");
    std::fs::write(&file, "no directory").unwrap();
    assert_eq!(claim_root(&file).unwrap_err().kind(), io::ErrorKind::NotADirectory);
    assert!(started.elapsed() < LONG);
}

/// A door to a root on a file system that knows no locks.
struct Lockless<D>(D);

impl<D: Door> Door for Lockless<D> {
    type Listener = D::Listener;
    type Stream = D::Stream;

    fn lock_target(&self) -> io::Result<Option<File>> {
        Ok(None)
    }
    fn stand_in(&self) -> Option<File> {
        self.0.stand_in()
    }
    fn open(&self) -> io::Result<(Self::Listener, Vec<u8>)> {
        self.0.open()
    }
    fn accept(listener: &Self::Listener) -> io::Result<Self::Stream> {
        D::accept(listener)
    }
    fn knock(&self) -> io::Result<(Self::Stream, Vec<u8>)> {
        self.0.knock()
    }
    fn limit(stream: &Self::Stream, within: Duration) -> io::Result<()> {
        D::limit(stream, within)
    }
    fn never_wait(stream: &Self::Stream) -> io::Result<()> {
        D::never_wait(stream)
    }
    fn remove(&self) {
        self.0.remove();
    }
    fn notes(&self) -> io::Result<PathBuf> {
        self.0.notes()
    }
}

/// Where the lock cannot be kept anywhere the application still runs; what answers at the door is told
/// from that.
#[test]
fn a_system_without_locks_still_has_a_process() {
    let scratch = Scratch::new("lockless");
    let door = || Lockless(LoopbackDoor::within(&scratch.0.join("doors"), "test"));
    #[cfg(unix)]
    forbid(&scratch.0.join("doors"), "test.door.lock", 0o000);
    let instance = first(through(door(), &HandedLaunch::default(), LONG));
    unanswered(through(door(), &link("codepuppy://one"), SHORT));
    drop(instance);
    first(through(door(), &HandedLaunch::default(), LONG));
}

/// A launch that was acted on is done, though the process that did had gone before anybody listened.
#[test]
fn a_launch_that_was_taken_does_not_start_another_process_afterwards() {
    let scratch = Scratch::new("taken");
    let root = scratch.root();
    let instance = first(claim(&root, &HandedLaunch::default(), LONG));
    let pending = unanswered(claim(&root, &link("codepuppy://once"), SHORT));
    assert_eq!(next(&instance), [link("codepuppy://once")]);
    drop(instance);
    let done = pending.go_on(LONG).unwrap();
    assert!(matches!(done, InstanceClaim::HandedOver), "it acts a second time: {done:?}");
    first(claim(&root, &HandedLaunch::default(), LONG));
}

/// Whoever claims a root without taking launches has it all the same, and lets go of it with the last copy
/// of the proof.
#[test]
fn a_root_is_held_until_the_last_proof_of_it_has_gone() {
    let (scratch, other) = (Scratch::new("proof"), Scratch::new("proof-other"));
    let (root, held) = (scratch.root(), |claim: io::Result<Option<RootOwnership>>| claim.unwrap().is_none());
    let owner = claim_root(&root).unwrap().expect("nobody else is here");
    assert!(owner.is_of(&root.join("../cp")) && !owner.is_of(&other.root()));
    let copy = owner.clone();
    drop(owner);
    assert!(held(claim_root(&root)), "a copy was left");
    let pending = unanswered(claim(&root, &link("codepuppy://waits"), SHORT));
    let beside = claim_root(&other.root()).unwrap().expect("another root has a process of its own");
    drop((copy, beside));
    let instance = first(pending.go_on(LONG).unwrap());
    assert!(held(claim_root(&root)));
    let copy = instance.ownership().clone();
    drop(instance);
    assert!(held(claim_root(&root)), "what the process still runs keeps the root");
    drop(copy);
    assert!(claim_root(&root).unwrap().is_some());
}

/// Another thread may be starting a program at that very moment. Until that has become the program it has a
/// copy of all this process has open.
#[cfg(unix)]
#[test]
fn a_root_is_free_with_the_end_of_its_last_proof_whatever_is_being_started() {
    let scratch = Scratch::new("starting");
    let root = scratch.root();
    let owner = claim_root(&root).unwrap().expect("nobody else is here");
    let Hold::Lock(lock) = &owner.0._hold else { panic!("nothing is locked here") };
    let copy = std::process::Stdio::from(lock.0.try_clone().unwrap());
    let mut starting = std::process::Command::new("/bin/sleep").arg("600").stdin(copy).spawn().unwrap();
    drop(owner);
    let is_free = claim_root(&root).unwrap().is_some();
    starting.kill().unwrap();
    starting.wait().unwrap();
    assert!(is_free, "a program that is being started keeps the root");
}

/// Tells this test binary, by a data root, to be the process of it.
#[cfg(unix)]
const PLAYS_OWNER: &str = "CODEPUPPY_ONE_PLAYS_OWNER";

/// A process that has a data root, and what it says.
#[cfg(unix)]
struct Owner {
    process: std::process::Child,
    said: Box<dyn Iterator<Item = String>>,
}

#[cfg(unix)]
impl Owner {
    /// Starts this test binary for `test`, which says [`Owner::RUNS`] once it has `root`.
    fn start(test: &str, root: &Path) -> Self {
        Self::start_in(test, root, &[])
    }

    /// The same with these variables in its environment.
    fn start_in(test: &str, root: &Path, variables: &[(&str, PathBuf)]) -> Self {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        let mut process = Command::new(std::env::current_exe().unwrap())
            .args([&format!("single_instance::tests::{test}"), "--exact", "--nocapture"])
            .env(PLAYS_OWNER, root)
            .envs(variables.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let said = std::io::BufReader::new(process.stdout.take().unwrap()).lines().map_while(Result::ok);
        let mut owner = Self { process, said: Box::new(said) };
        owner.says(Self::RUNS);
        owner
    }

    const RUNS: &str = "owner runs";

    /// Waits until it says `what`.
    fn says(&mut self, what: &str) -> String {
        self.said.find(|line| line.contains(what)).unwrap_or_else(|| panic!("it ended without {what}"))
    }

    fn signal(&self, name: &str) {
        let pid = self.process.id().to_string();
        assert!(std::process::Command::new("/bin/kill").args(["-s", name, &pid]).status().unwrap().success());
    }
}

#[cfg(unix)]
impl Drop for Owner {
    fn drop(&mut self) {
        self.process.kill().ok();
        self.process.wait().ok();
    }
}

/// Where the file system of the root knows no locks it still has one process, with a window or without one,
/// until that has given it up.
#[cfg(unix)]
#[test]
fn a_root_without_locks_has_one_process_until_that_gives_it_up() {
    let door = |root: &Path| Lockless(door_of(root).unwrap().1);
    let held = |root: &Path| matches!(place(&Arc::new(door(root))).unwrap(), Place::Held);
    if let Ok(root) = std::env::var(PLAYS_OWNER) {
        // As a run without a window does: it takes no launch.
        let root = directory_identity(Path::new(&root)).unwrap();
        let _owned = own(&Arc::new(door(&root.canonical)), &root).unwrap().expect("another one has it");
        println!("{}", Owner::RUNS);
        loop {
            std::thread::park();
        }
    }
    let (scratch, other) = (Scratch::new("no-locks"), Scratch::new("no-locks-other"));
    let root = scratch.root();
    let owner = Owner::start("a_root_without_locks_has_one_process_until_that_gives_it_up", &root);
    assert!(held(&root), "two processes without a window have one data root");
    assert!(!held(&other.root()), "another root is another process's");
    let window = unanswered(through(door(&root), &link("codepuppy://window"), SHORT));
    drop(owner);
    let instance = first(window.go_on(LONG).unwrap());
    assert!(held(&root), "a window has the root as well");

    // While it quits it takes no launch, and what it still runs writes there.
    instance.close();
    let next = unanswered(through(door(&root), &link("codepuppy://next"), SHORT));
    let still_runs = instance.ownership().clone();
    drop(instance);
    assert!(held(&root), "a process that quits loses its root before it has gone");
    let next = unanswered(next.go_on(SHORT).unwrap());
    drop(still_runs);
    drop(first(next.go_on(LONG).unwrap()));
    assert!(!held(&root), "it lets go of it with its end");
}

/// The door is only how a launch gets in. Without it, or once somebody tidied the folder it is in, the root
/// still has its one process.
#[cfg(unix)]
#[test]
fn a_root_without_locks_has_one_process_though_its_door_cannot_open_or_is_gone() {
    let scratch = Scratch::new("no-door");
    let root = directory_identity(&scratch.root()).unwrap();
    let door = door_of(&root.canonical).unwrap().1;
    let starts = || own(&Arc::new(Lockless(door_of(&root.canonical).unwrap().1)), &root).unwrap();
    door.ready().unwrap();
    // No socket is made where a directory is.
    std::fs::create_dir(door.socket()).unwrap();
    let owner = starts();
    let second = starts();
    std::fs::remove_dir(door.socket()).unwrap();
    assert!(owner.is_some(), "the application runs without a door as well");
    assert!(second.is_none(), "two processes have one data root");
    drop(owner);
    let owner = starts().expect("the one before gave it up");
    std::fs::remove_file(door.socket()).unwrap();
    assert!(starts().is_none(), "two processes have one data root once the socket is gone");
    drop(owner);
    assert!(starts().is_some());
}

/// Of those that start at the same moment, beside the door of one that died, one has the root.
#[cfg(unix)]
#[test]
fn one_of_many_that_start_at_once_has_a_root_without_locks() {
    let scratch = Scratch::new("at-once");
    let root = scratch.root();
    for round in 0..40 {
        let door = door_of(&root).unwrap().1;
        door.ready().unwrap();
        drop(std::os::unix::net::UnixListener::bind(door.socket()).unwrap());
        // A program that another case is just starting has a copy of the listener until it runs, and the door
        // answers for that long. That of a process that died refuses, so the eight start once this one does.
        let deadline = Instant::now() + LONG;
        while door.knock().is_ok() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let at_once = std::sync::Barrier::new(8);
        let places: Vec<_> = std::thread::scope(|scope| {
            let start = || {
                let door = Arc::new(Lockless(door_of(&root).unwrap().1));
                at_once.wait();
                place(&door).unwrap()
            };
            let starts: Vec<_> = (0..8).map(|_| scope.spawn(start)).collect();
            starts.into_iter().map(|start| start.join().unwrap()).collect()
        });
        let free = places.iter().filter(|place| matches!(place, Place::Free(_))).count();
        assert_eq!(free, 1, "in round {round}");
    }
}

/// Keeps a file called `name` in `folder` that this user may do with what `mode` says.
#[cfg(unix)]
fn forbid(folder: &Path, name: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(folder).unwrap();
    let path = folder.join(name);
    std::fs::write(&path, "").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A lock that somebody took the right to write from, or any, still has one process of those that start at the same
/// moment: all of them knock before one could answer, and each would get a port of its own.
#[cfg(unix)]
#[test]
fn one_of_many_that_start_at_once_has_a_root_whose_lock_cannot_be_written() {
    for mode in [0o400, 0o000] {
        let scratch = Scratch::new("unwritable-lock");
        let doors = scratch.0.join("doors");
        forbid(&doors, "test.lock", mode);
        for round in 0..40 {
            let at_once = std::sync::Barrier::new(8);
            let places: Vec<_> = std::thread::scope(|scope| {
                let start = || {
                    let door = Arc::new(LoopbackDoor::within(&doors, "test"));
                    at_once.wait();
                    place(&door)
                };
                let starts: Vec<_> = (0..8).map(|_| scope.spawn(start)).collect();
                starts.into_iter().map(|start| start.join().unwrap()).collect()
            });
            let free = places.iter().filter(|place| matches!(place, Ok(Place::Free(_)))).count();
            if free != 1 {
                // Each of them would wait for the door of another one to shut.
                places.into_iter().for_each(std::mem::forget);
                panic!("{free} of eight have it in round {round} with {mode:o}");
            }
        }
    }
}

/// Two shells of one user may name a temporary directory each. The processes started in them find each other,
/// and the next one finds what a process that died noted.
#[cfg(unix)]
#[test]
fn a_port_is_found_from_every_shell_of_its_user() {
    let door = |root: &str| LoopbackDoor::of(Path::new(root), "test").unwrap();
    if let Ok(root) = std::env::var(PLAYS_OWNER) {
        let place = place(&Arc::new(door(&root))).unwrap();
        println!("{}", Owner::RUNS);
        println!("has it: {}, notes {}", matches!(place, Place::Free(_)), door(&root).notes().unwrap().display());
        loop {
            std::thread::park();
        }
    }
    let scratch = Scratch::new("shells");
    let mut said = Vec::new();
    let _owners = ["one", "two"].map(|shell| {
        let temporary = scratch.0.join(shell);
        std::fs::create_dir_all(&temporary).unwrap();
        let mut variables = Vec::from(["TEMP", "TMP", "TMPDIR"].map(|name| (name, temporary.clone())));
        variables.push(("LOCALAPPDATA", scratch.0.join("local")));
        let mut owner = Owner::start_in("a_port_is_found_from_every_shell_of_its_user", &scratch.root(), &variables);
        said.push(owner.says("has it"));
        owner
    });
    let notes = scratch.0.join("local/codepuppy-instances/test.children");
    assert_eq!(said, [true, false].map(|has_it| format!("has it: {has_it}, notes {}", notes.display())));
}

/// A process that stands still keeps the root to itself: nobody takes its place, and a launch acts there
/// once when it goes on, though it answers long after the launch asked for the first time.
#[cfg(unix)]
#[test]
fn a_launch_acts_once_though_the_process_that_runs_answers_late() {
    if let Ok(root) = std::env::var(PLAYS_OWNER) {
        let instance = first(claim(Path::new(&root), &HandedLaunch::default(), LONG));
        println!("{}", Owner::RUNS);
        loop {
            for launch in act(&instance) {
                println!("took {}", launch.deep_links.concat().len());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let scratch = Scratch::new("late");
    let root = scratch.root();
    let mut owner = Owner::start("a_launch_acts_once_though_the_process_that_runs_answers_late", &root);
    owner.signal("STOP");
    // One of them says more than the system keeps for a process that does not read.
    let launches = [String::from("codepuppy://late"), "x".repeat(300_000)];
    let mut pending: Vec<_> = launches.iter().map(|text| unanswered(claim(&root, &link(text), SHORT))).collect();
    for _ in 0..3 {
        assert!(claim_root(&root).unwrap().is_none(), "a second process has the root of one that stands still");
        pending = pending.into_iter().map(|pending| unanswered(pending.go_on(SPEAKS_WITHIN).unwrap())).collect();
    }
    owner.signal("CONT");
    for pending in pending {
        assert!(matches!(pending.go_on(LONG).unwrap(), InstanceClaim::HandedOver));
    }
    let mut took = [owner.says("took"), owner.says("took")];
    took.sort();
    assert_eq!(took, ["took 16", "took 300000"]);
    // What came after both is the next it takes.
    assert!(matches!(claim(&root, &link("last"), LONG), InstanceClaim::HandedOver));
    assert_eq!(owner.says("took"), "took 4", "a launch acted twice");
}

/// A process that died has let go of the root. A launch it did not take has the place then, and what it left
/// running ends before anything takes its place.
#[cfg(unix)]
#[test]
fn a_process_that_died_leaves_the_root_and_nothing_that_runs() {
    use std::os::unix::process::CommandExt;
    if let Ok(root) = std::env::var(PLAYS_OWNER) {
        let instance = first(claim(Path::new(&root), &HandedLaunch::default(), LONG));
        let mut child = std::process::Command::new("/bin/sleep").arg("600").process_group(0).spawn().unwrap();
        instance.ownership().child_started(child.id());
        println!("child {}", child.id());
        println!("{}", Owner::RUNS);
        child.wait().unwrap();
        return;
    }
    let scratch = Scratch::new("died");
    let root = scratch.root();
    let mut owner = Owner::start("a_process_that_died_leaves_the_root_and_nothing_that_runs", &root);
    let table = || {
        let args = ["-A", "-o", "pid=,ppid=,command="];
        let printed = std::process::Command::new("/bin/ps").args(args).output().unwrap().stdout;
        String::from_utf8(printed).unwrap()
    };
    let parent = format!(" {} ", owner.process.id());
    let child: u32 = table()
        .lines()
        .find(|line| line.contains(&parent) && line.contains("/bin/sleep 600"))
        .and_then(|line| line.split_whitespace().next()?.parse().ok())
        .expect("it started nothing");
    let runs = || table().lines().any(|line| line.trim_start().starts_with(&format!("{child} ")));
    owner.signal("STOP");
    let pending = unanswered(claim(&root, &link("codepuppy://next"), SHORT));
    owner.process.kill().unwrap();
    owner.process.wait().unwrap();
    let instance = first(pending.go_on(LONG).unwrap());
    assert!(runs(), "a child outlives its parent");
    // Whoever dies before it asked leaves the note to the one after it.
    drop(instance);
    let ownership = claim_root(&root).unwrap().unwrap();
    assert_eq!(ownership.end_left_behind(LONG), EndState::Ended);
    assert!(!runs(), "what the process that died had started still runs");
    ownership.child_started(child);
    drop(ownership);
    let next = claim_root(&root).unwrap().unwrap();
    assert_eq!(next.end_left_behind(Duration::ZERO), EndState::Ended, "it has gone");
}

/// A look that failed has not found that nothing runs.
#[cfg(unix)]
#[test]
fn what_nobody_noted_ends_though_the_system_does_not_say_at_first_what_runs() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let scratch = Scratch::new("unsaid");
    let ownership = claim_root(&scratch.root()).unwrap().unwrap();
    let unsaid = ownership.end_those_of(Duration::ZERO, || None);
    assert_eq!(unsaid, EndState::Unknown, "nobody knows whether one still runs");
    let mut left = std::process::Command::new("/bin/sleep").arg("600").process_group(0).spawn().unwrap();
    let mut says = [None, None, Some(vec![StartedProcess::now(left.id())])].into_iter();
    let have_gone = ownership.end_those_of(LONG, || says.next().unwrap());
    let ended = left.try_wait().unwrap();
    left.kill().ok();
    left.wait().unwrap();
    assert_eq!(have_gone, EndState::Ended);
    assert!(ended.is_some_and(|ended| ended.signal().is_some()), "it still ran: {ended:?}");
    let nothing = ownership.end_those_of(Duration::ZERO, || panic!("it was said"));
    assert_eq!(nothing, EndState::Ended, "there is nothing left");
}

/// What a process that died left running is there, and the system says nothing of it this once. That is not its end: it
/// stays on record, so nothing takes its place, and it ends the next time.
#[cfg(target_os = "macos")]
#[test]
fn what_was_left_behind_has_not_gone_because_the_system_says_nothing_of_it_once() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let scratch = Scratch::new("unread");
    let owns = || claim_root(&scratch.root()).unwrap().unwrap();
    let mut left = std::process::Command::new("/bin/sleep").arg("600").process_group(0).spawn().unwrap();
    owns().child_started(left.id());
    let told = {
        let _unsaid = crate::process::unsaid::Unsaid::of(left.id(), crate::process::unsaid::What::All);
        owns().end_those_of(SHORT, || Some(Vec::new()))
    };
    let ran = left.try_wait().unwrap().is_none();
    let have_gone = owns().end_left_behind(LONG);
    let ended = left.try_wait().unwrap();
    left.kill().ok();
    left.wait().unwrap();
    assert_eq!((told, ran, have_gone), (EndState::Unknown, true, EndState::Ended));
    assert!(ended.is_some_and(|ended| ended.signal().is_some()), "it still ran: {ended:?}");
}

/// Without a held lock or an open listening door (for example when the instance folder is unwritable
/// while the data root itself is writable), no launch may become first or receive [`RootOwnership`].
#[cfg(unix)]
#[test]
fn nobody_is_first_without_holding_a_lock_or_the_listening_door() {
    use std::os::unix::fs::PermissionsExt;

    struct RestoreMode(PathBuf);
    impl Drop for RestoreMode {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        }
    }

    let scratch = Scratch::new("unwritable-doors");
    let root = directory_identity(&scratch.root()).unwrap();
    let doors = scratch.0.join("doors");
    std::fs::create_dir_all(&doors).unwrap();
    let _restore = RestoreMode(doors.clone());
    std::fs::set_permissions(&doors, std::fs::Permissions::from_mode(0o500)).unwrap();

    let attempt = || {
        let brought = serde_json::to_vec(&Brought { id: launch_id(), launch: HandedLaunch::default() }).unwrap();
        let door = Arc::new(LoopbackDoor::within(&doors, "test"));
        Bringing { door, root: root.clone(), brought, stream: None, pause: LOOK_AGAIN }.go_on(SHORT)
    };
    let one = attempt();
    let two = attempt();
    let root_claim = own(&Arc::new(LoopbackDoor::within(&doors, "test")), &root);

    let firsts = [&one, &two].into_iter().filter(|res| matches!(res, Ok(InstanceClaim::First(_)))).count();
    assert_eq!(
        (firsts, one.is_err(), two.is_err(), root_claim.is_err()),
        (0, true, true, true),
        "one={one:?}, two={two:?}, root_claim={root_claim:?}"
    );
    assert_eq!(std::fs::read_dir(scratch.root()).unwrap().count(), 0, "unclaimed root must remain untouched");
}
