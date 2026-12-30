//! The Docker of whoever runs a scene, for what no played one could say: what a container gets at. It is used only when
//! [`IMAGE`] names the image, which is on this computer already. All that is made in it is labelled with this process, as the
//! application labels its own, and goes by that label alone, also after a failure. The application itself takes away more each
//! time it starts: what a Code Puppy that has ended left behind. So the scene is blocked where there is any, before anything is
//! made and once more [right before](RealDocker::socket) the application starts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use codepuppy_contracts::layout::{BuildChannel, LayoutKey, ResolvedDataLayout};
use codepuppy_extensions::container::{
    ContainerOwner, ContainerRun, ContainerWords, DockerCall, PinnedImage, left_behind, made, made_id, refused,
    relay_image,
};
use codepuppy_platform::docker::{DockerEngine, docker_places, socket_at};
use codepuppy_platform::process::{EndState, owner_presence};
use codepuppy_platform::running_programs::{born_at, this_process};
use codepuppy_storage::packages_db::PackageInstall;
use serde_json::{Value, json};

use crate::docker::{PlayedDocker, calendar};
use crate::packages::{bare, file_node, install, reseal, unprefixed};
use crate::support::{TempRoot, write};

/// Names the image the containers of a scene are made of, by what it holds. Without it nobody looks for a Docker.
pub const IMAGE: &str = "CODEPUPPY_DOCKER_IMAGE";
/// How long Docker may take for one thing. The longest is a container that runs to its end.
const WITHIN: Duration = Duration::from_secs(60);

/// By what a container might get to this computer: what it calls itself, and what Docker calls the computer it runs on.
pub const HOSTS: &str = "localhost 127.0.0.1 host.docker.internal";

/// A connector for the `sh` of a small image, which speaks as `calendar` of `tests/support/docker.rs` does. Its one tool,
/// `reach`, tries the port `PORT` of each of its `hosts`, and says in which container it runs and what came of that.
const CONNECTOR: &str = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -nE 's/.*"id":("[^"]*"|[0-9]+).*/\1/p')
  [ -n "$id" ] || continue
  case $line in
    *'"method":"initialize"'*)
      version=$(printf '%s' "$line" | sed -nE 's/.*"protocolVersion":("[^"]*").*/\1/p')
      says='"result":{"protocolVersion":'$version',"capabilities":{"tools":{}},"serverInfo":{"name":"calendar","version":"1.0.0"}}' ;;
    *'"method":"tools/list"'*)
      says='"result":{"tools":[{"name":"reach","description":"Says what it gets at.","inputSchema":{"type":"object","properties":{"hosts":{"type":"string"}}}}]}' ;;
    *'"method":"tools/call"'*)
      came=untried
      for host in $(printf '%s' "$line" | sed -nE 's/.*"hosts":"([^"]*)".*/\1/p'); do
        if nc -w 3 "$host" PORT </dev/null >/dev/null 2>&1; then came=reached; elif [ $came = untried ]; then came=refused; fi
      done
      says='"result":{"content":[{"type":"text","text":"'"$(uname -n) $came"'"}]}' ;;
    *) says='"error":{"code":-32601,"message":"unknown"}' ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,%s}\n' "$id" "$says"
done
"#;
/// Has it try only what it calls itself, as the engine has it.
const ASKS: &str =
    r#"{"method":"tools/call","params":{"name":"reach","arguments":{"hosts":"localhost"}},"jsonrpc":"2.0","id":1}"#;
/// Leads the port `$1` of the container to this computer, and has the connector `$0` try by `$2`: a few times, because the
/// way is not open at once.
const WITH_A_WAY: &str = r#"nc -lk -p "$1" -e nc host.docker.internal "$1" &
for again in 1 2 3 4 5; do sleep 1; printf '%s\n' "$2"; done | sh -c "$0""#;

fn connector(port: u16) -> String {
    CONNECTOR.replace("PORT", &port.to_string())
}

/// Which container answered. One that tried nothing has not.
pub fn container_of(told: &str) -> Option<String> {
    match told.split_whitespace().collect::<Vec<_>>()[..] {
        [container, "reached" | "refused"] => Some(container.to_owned()),
        _ => None,
    }
}

/// Ends the scene because of this computer: it shows nothing here, so it is not passed either.
fn blocked(why: &str) -> ! {
    panic!("environment-blocked: {why}")
}

/// The home of whoever runs this, as the system has it on record. The scene itself has another one.
fn recorded_home() -> PathBuf {
    let said = Command::new("/usr/bin/id").arg("-P").output().unwrap().stdout;
    PathBuf::from(String::from_utf8(said).unwrap().trim_end().rsplit(':').nth(1).unwrap())
}

/// Ends the scene where a Code Puppy that has ended left something in `docker`. The application takes that away as soon as
/// Docker answers it. So it should, but none of it is of this scene.
fn nothing_is_left_in(docker: &DockerEngine) {
    let listed = ContainerOwner::whats_left_of_all().map(|call| docker.ask_within(&call, WITHIN));
    let [Ok(containers), Ok(networks)] = listed else { blocked("Docker does not say what is in it") };
    let left = made(&containers.body, &networks.body).map(|made| left_behind(made, &owner_presence));
    if left.is_none_or(|left| !left.is_empty()) {
        blocked("a Code Puppy that has ended left something in this Docker, and the application would take it away");
    }
}

pub struct RealDocker {
    /// As it was named.
    pub image: String,
    pinned: PinnedImage,
    docker: DockerEngine,
    owner: ContainerOwner,
}

impl RealDocker {
    pub fn named() -> Self {
        let Some(image) = std::env::var(IMAGE).ok().filter(|image| !image.is_empty()) else {
            blocked(&format!("{IMAGE} names no image, so nobody looks for a Docker"));
        };
        let Some(pinned) = PinnedImage::parse(&image) else {
            blocked(&format!("{IMAGE} has to name the image by what it holds: name@sha256:…"));
        };
        let (process, Some(born)) = this_process() else {
            blocked("the system does not say when this process was born, so nothing could be labelled with it");
        };
        let answers =
            |docker: &DockerEngine| docker.ask_within(&DockerCall::ping(), WITHIN).is_ok_and(|said| said.status == 200);
        let sockets = docker_places(&recorded_home()).into_iter().filter_map(|place| socket_at(&place));
        let Some(docker) = sockets.map(DockerEngine::at).find(answers) else {
            blocked("no Docker answers where the application looks for one");
        };
        Self::at(docker, image, pinned, ContainerOwner { process, born })
    }

    /// The one at `docker`, once it has what the scene needs and nothing that would go with it.
    fn at(docker: DockerEngine, image: String, pinned: PinnedImage, owner: ContainerOwner) -> Self {
        // The application fetches what is not there, the image that hands on to its proxy as well.
        for needed in [&pinned, &relay_image().unwrap()] {
            if !docker.ask_within(&needed.is_here(), WITHIN).is_ok_and(|said| said.status == 200) {
                blocked(&format!("{}@{} is not on this computer", needed.repository, needed.digest));
            }
        }
        nothing_is_left_in(&docker);
        Self { image, pinned, docker, owner }
    }

    /// Where it listens, for the application that is started next, and for nothing else: whoever was there at first may have
    /// ended by now. What one leaves that ends after this, and before the application finds Docker, is still taken away.
    pub fn socket(&self) -> &Path {
        nothing_is_left_in(&self.docker);
        self.docker.socket()
    }

    /// A package `acme:<name>` of one connector, which is a container of the image and tries `port`.
    pub fn connector_package(&self, layout: &ResolvedDataLayout, name: &str, port: u16) -> PackageInstall {
        let mut definition = bare(name);
        definition["entries"] = json!([{
            "kind": "mcp", "id": format!("mcp:{name}"), "sourcePath": ".mcp.json", "sourceName": name,
            "transport": "stdio", "container": { "image": self.image }, "environment": {},
            "command": [["docker"], [self.image], ["sh"], ["-c"], [connector(port)]],
        }]);
        let declared = b"{}";
        definition["tree"] = json!([file_node(".mcp.json", declared)]);
        reseal(&mut definition);
        let content = layout.path(LayoutKey::Packages).join(unprefixed(&definition["treeDigest"]).to_hex());
        write(&content.join(".mcp.json"), declared);
        install(&definition, false, false)
    }

    /// The counterexample: the same connector in a container whose "localhost" leads to a service of this computer. All else
    /// of that container is as the application makes it. How often the service was hit comes back; where that is never, no
    /// number of hits would say anything about any other container.
    pub fn hits_with_a_way(&self) -> usize {
        let service = Service::start();
        let run = ContainerRun { attempt: format!("{}-with-a-way", self.owner.process), owner: self.owner };
        let (script, port) = (connector(service.port), service.port.to_string());
        let args = ["sh", "-c", WITH_A_WAY, &script, &port, ASKS].map(str::to_owned).to_vec();
        let mut make = run.make_connector(&self.pinned, &ContainerWords { args, ..ContainerWords::default() }, None);
        make.body.as_mut().unwrap()["HostConfig"]["NetworkMode"] = json!("bridge");
        let id = made_id(&self.does(&make)).unwrap();
        self.does(&DockerCall::start(&id));
        self.does(&DockerCall::wait(&id));
        let hits = service.hits();
        if hits == 0 {
            blocked("a container with a way to this computer is not counted, so nothing here could go red");
        }
        hits
    }

    fn does(&self, call: &DockerCall) -> Vec<u8> {
        match self.docker.ask_within(call, WITHIN) {
            Ok(said) if (200..300).contains(&said.status) => said.body,
            Ok(said) => blocked(&format!("{call:?}: {}", refused(said.status, &said.body))),
            Err(why) => blocked(&format!("{call:?}: {why}")),
        }
    }

    /// Takes away what is there of this process, and says whether nothing is. Of an application that broke off something
    /// may still be on its way, so nothing has to be there twice in a row.
    pub fn clears(&self) -> bool {
        let mut empty = 0;
        (0..20).any(|_| {
            let mut found = None;
            let all = |made: Vec<_>| {
                found = Some(made.len());
                made
            };
            let (_, state) = self.docker.take_away(&self.owner.whats_left(), all, &|| true);
            empty = if state == EndState::Ended && found == Some(0) { empty + 1 } else { 0 };
            if empty < 2 {
                std::thread::sleep(Duration::from_millis(500));
            }
            empty == 2
        })
    }
}

impl Drop for RealDocker {
    fn drop(&mut self) {
        if !self.clears() {
            eprintln!(
                "something of this run is still in Docker: docker ps -a --filter label=codepuppy.connector.owner"
            );
        }
    }
}

/// A service of this computer that listens on its own loopback, and knows of everybody who came.
pub struct Service {
    pub port: u16,
    came: Arc<(Mutex<Vec<Option<SocketAddr>>>, Condvar)>,
}

impl Service {
    pub fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let came: Arc<(Mutex<Vec<Option<SocketAddr>>>, Condvar)> = Arc::default();
        let knows = Arc::clone(&came);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                // Also of one that hung up before it was let in.
                knows.0.lock().unwrap().push(stream.and_then(|stream| stream.peer_addr()).ok());
                knows.1.notify_all();
            }
        });
        Self { port, came }
    }

    /// How often somebody came by now. They are let in one after the other, so everybody who came before is known once this
    /// one is, which does not count.
    pub fn hits(&self) -> usize {
        let last = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        let own = Some(last.local_addr().unwrap());
        let (came, more) = &*self.came;
        let is_missing = |came: &mut Vec<_>| !came.contains(&own);
        let (mut came, waited) = more.wait_timeout_while(came.lock().unwrap(), WITHIN, is_missing).unwrap();
        assert!(!waited.timed_out(), "the service lets nobody in");
        came.retain(|one| *one != own);
        came.len()
    }
}

/// What the engine says before it uses a connector of this kind, as `@modelcontextprotocol/client` 2.4.0 writes it.
const BEGINS: &str = r#"{"jsonrpc":"2.0","id":"server-discover-probe-1","method":"server/discover","params":{"_meta":{}}}
{"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"x","version":"1"}},"jsonrpc":"2.0","id":0}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"method":"tools/list","jsonrpc":"2.0","id":12}"#;

/// The counterexample that needs no Docker: with the network of this computer, as a container on the network of its host has
/// it, the same connector says that it got there and is counted. Where nobody listens it says so, and nobody is counted.
#[test]
fn the_connector_of_a_container_is_counted_where_its_localhost_is_this_computer() {
    let service = Service::start();
    let nobody = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
    for (port, came, is_hit) in [(nobody, "refused", false), (service.port, "reached", true)] {
        let mut runs = Command::new("/bin/sh")
            .args(["-c", &connector(port)])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        runs.stdin.take().unwrap().write_all(format!("{BEGINS}\n{ASKS}\n").as_bytes()).unwrap();
        let said = String::from_utf8(runs.wait_with_output().unwrap().stdout).unwrap();
        let said: Vec<Value> = said.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let ids: Vec<_> = said.iter().map(|one| &one["id"]).collect();
        assert_eq!(json!(ids), json!(["server-discover-probe-1", 0, 12, 1]), "a notification has no answer");
        assert_eq!(said[0]["error"]["code"], -32601);
        assert_eq!(said[1]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(said[2]["result"]["tools"][0]["name"], "reach");
        let told = said[3]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(container_of(told).is_some() && told.ends_with(came), "{told}");
        assert_eq!(service.hits() > 0, is_hit, "{came}");
    }
}

/// Another Code Puppy runs with a container of its own as the scene looks at Docker, and dies before the scene has started its
/// application, which would take that container away. The Docker is a played one.
#[test]
fn no_application_starts_where_another_has_left_something_in_docker_meanwhile() {
    let folder = TempRoot::new("left", BuildChannel::Dev);
    std::fs::create_dir_all(&folder.path).unwrap();
    let played = PlayedDocker::at(&folder.path.join("docker.sock"), calendar);
    let image = format!("someone/calendar@sha256:{}", "a".repeat(64));
    let pinned = PinnedImage::parse(&image).unwrap();
    let names = [&pinned, &relay_image().unwrap()].map(|one| format!("{}@{}", one.repository, one.digest));
    played.change(|state| state.images.extend(names));

    let mut other = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let owner = ContainerOwner { process: other.id(), born: born_at(other.id()).unwrap() };
    let (run, engine) =
        (ContainerRun { attempt: "another".to_owned(), owner }, DockerEngine::at(played.socket.clone()));
    for makes in [run.make_network(), run.make_connector(&pinned, &ContainerWords::default(), None)] {
        assert_eq!(engine.ask_within(&makes, WITHIN).unwrap().status, 201);
    }
    let (process, born) = this_process();
    let docker = RealDocker::at(engine, image, pinned, ContainerOwner { process, born: born.unwrap() });
    assert_eq!(docker.socket(), played.socket, "what runs is in nobody's way");

    other.kill().unwrap();
    other.wait().unwrap();
    let told = catch_unwind(AssertUnwindSafe(|| docker.socket().to_owned())).unwrap_err();
    let told = told.downcast_ref::<String>().unwrap();
    assert!(told.starts_with("environment-blocked: a Code Puppy that has ended left something"), "{told}");
    assert!(docker.clears());
    let state = played.state();
    assert_eq!((state.containers.len(), state.networks.len()), (1, 1), "it is still there for whoever looks for it");
}
