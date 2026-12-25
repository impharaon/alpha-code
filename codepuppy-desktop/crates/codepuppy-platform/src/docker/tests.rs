use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use codepuppy_extensions::container::{
    ContainerOwner, ContainerRun, ContainerWords, PinnedImage, exit_code, made, made_id, remove,
};

use super::*;

#[path = "../../../../tests/support/docker.rs"]
mod played;

use played::{Does, PlayedDocker, calendar};

/// A folder whose name leaves room for the socket in it.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("cp-dk-{name}-{}", std::process::id()));
        fs::remove_dir_all(&folder).ok();
        fs::create_dir_all(&folder).unwrap();
        Self(fs::canonicalize(folder).unwrap())
    }

    fn socket(&self) -> PathBuf {
        self.0.join("docker.sock")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn image() -> PinnedImage {
    PinnedImage::parse(&format!("someone/calendar@sha256:{}", "a".repeat(64))).unwrap()
}

fn run() -> ContainerRun {
    ContainerRun { attempt: "one".to_owned(), owner: ContainerOwner { process: 42, born: 7 } }
}

const ON: &dyn Fn() -> bool = &|| true;

#[test]
fn docker_is_found_behind_links_and_only_where_it_is_a_socket() {
    let folder = Folder::new("places");
    let docker = PlayedDocker::at(&folder.socket(), calendar);
    let (link, chain, file) = (folder.0.join("link"), folder.0.join("chain"), folder.0.join("file"));
    std::os::unix::fs::symlink("docker.sock", &link).unwrap();
    std::os::unix::fs::symlink(&link, &chain).unwrap();
    fs::write(&file, "no socket").unwrap();
    for place in [&docker.socket, &link, &chain] {
        assert_eq!(socket_at(place).as_ref(), Some(&docker.socket), "{}", place.display());
    }
    let around = folder.0.join("around");
    std::os::unix::fs::symlink("around", &around).unwrap();
    for place in [&file, &folder.0.join("nothing"), &around, &folder.0] {
        assert_eq!(socket_at(place), None, "{}", place.display());
    }
}

#[test]
fn an_answer_in_parts_is_whole_and_one_nobody_waits_for_ends() {
    let folder = Folder::new("asks");
    let docker = PlayedDocker::at(&folder.socket(), calendar);
    let engine = DockerEngine::at(docker.socket.clone());
    let ping = engine.ask_within(&DockerCall::ping(), Duration::from_secs(10)).unwrap();
    assert_eq!(ping, DockerAnswer { status: 200, body: b"OK".to_vec() });

    assert_eq!(engine.ask(&image().is_here(), ON).unwrap().status, 404);
    let fetched = engine.ask(&image().fetch(), ON).unwrap();
    assert_eq!(image().why_not_fetched(fetched.status, &fetched.body), None);
    assert_eq!(engine.ask(&image().is_here(), ON).unwrap().status, 200);
    docker.change(|state| state.fetch_fails = Some("no route to host".to_owned()));
    let fetched = engine.ask(&image().fetch(), ON).unwrap();
    let why = image().why_not_fetched(fetched.status, &fetched.body);
    assert_eq!(why, Some("docker.io/someone/calendar: no route to host".to_owned()));

    // Docker keeps silent, and whoever asked goes on for a while and no longer.
    docker.change(|state| state.holds = Some("create"));
    let asked = AtomicU32::new(0);
    let left = engine.ask(&image().fetch(), &|| asked.fetch_add(1, Ordering::SeqCst) < 3).unwrap_err();
    assert_eq!((left.kind(), asked.load(Ordering::SeqCst)), (io::ErrorKind::TimedOut, 4));
    docker.change(|state| state.holds = None);
    drop(docker);
    let gone = engine.ask(&DockerCall::ping(), ON).unwrap_err();
    assert_eq!(gone.kind(), io::ErrorKind::NotFound);
}

#[test]
fn what_a_container_writes_is_told_from_what_it_complains_of_and_its_end_says_how() {
    let folder = Folder::new("talks");
    let docker = PlayedDocker::at(&folder.socket(), |_, line| match line {
        "" => vec![Does::Complains("ready".to_owned())],
        "stop" => vec![Does::Writes("bye".to_owned()), Does::Ends(3)],
        line => vec![Does::Writes(format!("heard {line}"))],
    });
    let engine = DockerEngine::at(docker.socket.clone());
    let network = engine.ask(&run().make_network(), ON).unwrap();
    assert_eq!(network.status, 201);
    let connector = run().make_connector(&image(), &ContainerWords::default(), None);
    let id = made_id(&engine.ask(&connector, ON).unwrap().body).unwrap();
    let mut attached = engine.attach(&id, ON).unwrap();
    assert_eq!(engine.ask(&DockerCall::start(&id), ON).unwrap().status, 204);
    let mut input = attached.input().unwrap();
    input.write(b"you\n").unwrap();
    input.write(b"stop\n").unwrap();
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    while let Some(written) = attached.read().unwrap() {
        match written {
            ContainerOutput::Out(bytes) => out.extend(bytes),
            ContainerOutput::Errors(bytes) => errors.extend(bytes),
        }
    }
    assert_eq!((&*out, &*errors), (&b"heard you\nbye\n"[..], &b"ready\n"[..]));
    let ended = engine.ask(&DockerCall::wait(&id), ON).unwrap();
    assert_eq!(exit_code(&ended.body), Some(3));

    let [containers, networks] = run().whats_left().map(|call| engine.ask(&call, ON).unwrap().body);
    for call in remove(made(&containers, &networks).unwrap()) {
        assert_eq!(engine.ask(&call, ON).unwrap().status, 204, "{call:?}");
    }
    assert!(docker.is_empty());
    let refused = engine.attach(&id, ON).unwrap_err();
    assert_eq!(refused.to_string(), "attach: 404");
}

/// Its input ends, or whoever listens goes: both are heard at the other end at once.
#[test]
fn either_end_of_a_container_can_end_it() {
    let folder = Folder::new("ends");
    let docker = PlayedDocker::at(&folder.socket(), calendar);
    let engine = DockerEngine::at(docker.socket.clone());
    let start = |engine: &DockerEngine| {
        let connector = run().make_connector(&image(), &ContainerWords::default(), None);
        let id = made_id(&engine.ask(&connector, ON).unwrap().body).unwrap();
        let attached = engine.attach(&id, ON).unwrap();
        engine.ask(&DockerCall::start(&id), ON).unwrap();
        (id, attached)
    };
    let (id, mut attached) = start(&engine);
    attached.input().unwrap().finish();
    assert_eq!(attached.read().unwrap(), None);
    assert_eq!(exit_code(&engine.ask(&DockerCall::wait(&id), ON).unwrap().body), Some(0));

    let (_, mut attached) = start(&engine);
    let (input, is_over) = (attached.input().unwrap(), AtomicBool::new(false));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            assert_eq!(attached.read().unwrap(), None);
            is_over.store(true, Ordering::SeqCst);
        });
        input.cut();
    });
    assert!(is_over.load(Ordering::SeqCst));
}
