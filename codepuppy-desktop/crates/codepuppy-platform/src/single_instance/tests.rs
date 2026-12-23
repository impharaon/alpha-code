#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// What arrives next.
fn next(instance: &RunningInstance) -> Vec<HandedLaunch> {
    let deadline = Instant::now() + LONG;
    loop {
        let launches = instance.take_launches();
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
    let instance = first(claim_instance(&root, &HandedLaunch::default(), LONG));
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
            let second = scope.spawn(|| claim_instance(&spelled, &launch, LONG));
            assert_eq!(next(&instance), std::slice::from_ref(&launch), "{spelled:?}");
            assert!(matches!(second.join().unwrap(), InstanceClaim::HandedOver), "{spelled:?}");
        });
    }

    let other = Scratch::new("other");
    let beside = first(claim_instance(&other.root(), &link("codepuppy://beside"), LONG));
    assert!(instance.take_launches().is_empty() && beside.take_launches().is_empty());
}

/// What holds for a door of either kind. `door` opens the same one each time.
fn holds_for<D: Door + Sync>(door: impl Fn() -> D + Sync, left_behind: impl Fn(&D)) {
    let claim = |launch: &HandedLaunch, within| claim_through(door(), launch, within).unwrap();

    // A process that died took its lock with it and left its door.
    left_behind(&door());
    let instance = first(claim(&HandedLaunch::default(), LONG));

    // The bringer hears that its launch was taken, not that it arrived.
    let (woken, wakes) = mpsc::channel();
    instance.on_launch(move || woken.send(()).unwrap());
    std::thread::scope(|scope| {
        let second = scope.spawn(|| claim(&link("codepuppy://one"), LONG));
        wakes.recv_timeout(LONG).expect("nobody is told that a launch waits");
        std::thread::sleep(SHORT);
        assert!(!second.is_finished(), "nobody has acted on it yet");
        assert_eq!(instance.take_launches(), [link("codepuppy://one")]);
        assert!(matches!(second.join().unwrap(), InstanceClaim::HandedOver));
    });

    // One that is busy keeps the launch and is told of it again when it can be.
    assert!(matches!(claim(&link("codepuppy://busy"), SHORT), InstanceClaim::HandedOver));
    let (woken, wakes) = mpsc::channel();
    instance.on_launch(move || woken.send(()).unwrap());
    wakes.try_recv().expect("a launch that waited already is told as well");
    assert_eq!(instance.take_launches(), [link("codepuppy://busy")]);

    // Who only knocks, or says something else, changes nothing.
    drop(door().knock().unwrap());
    let (mut stream, secret) = door().knock().unwrap();
    stream.write_all(&[b"cp-inst0", secret.as_slice(), &2_u32.to_be_bytes(), b"{}"].concat()).unwrap();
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
        assert!(matches!(claim(&HandedLaunch::default(), SHORT), InstanceClaim::Unanswered));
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
        drop(UnixListener::bind(door.socket()).unwrap());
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
    let door = || LoopbackDoor::within(&scratch.0.join("doors"), "test").unwrap();
    holds_for(door, |door| std::fs::write(door.note(), "1 left-by-a-process-that-died").unwrap());
}

/// Any program on this computer can reach a port; only one that read the note is heard.
#[test]
fn a_port_opens_to_nobody_who_does_not_know_its_secret() {
    let scratch = Scratch::new("secret");
    let door = || LoopbackDoor::within(&scratch.0.join("doors"), "test").unwrap();
    let instance = first(claim_through(door(), &HandedLaunch::default(), LONG).unwrap());
    let (mut stream, secret) = door().knock().unwrap();
    let said = serde_json::to_vec(&link("codepuppy://forged")).unwrap();
    let bytes = u32::try_from(said.len()).unwrap().to_be_bytes();
    let guessed = vec![b'0'; secret.len()];
    stream.write_all(&[GREETING.as_slice(), &guessed, &bytes, &said].concat()).unwrap();
    assert!(answer(&mut stream).is_err());
    assert!(instance.take_launches().is_empty());
    assert!(!format!("{instance:?}").contains(std::str::from_utf8(&secret).unwrap()));
}

/// A root nobody can look at claims nothing, and says so at once.
#[test]
fn a_root_that_is_not_there_has_no_process() {
    let scratch = Scratch::new("missing");
    let started = Instant::now();
    let claim = claim_instance(&scratch.0.join("nowhere"), &HandedLaunch::default(), LONG);
    assert!(matches!(claim, InstanceClaim::Unanswered) && started.elapsed() < LONG);
}
