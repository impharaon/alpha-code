//! The connectors that reach something on this computer, asked for as the engine asks: a played Docker on a socket
//! of the test, and a small application in a folder of the test, which macOS starts as it does any other.
#![cfg(target_os = "macos")]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
use codepuppy_engine::sidecar_wire::{ConnectorLaunchReply, ConnectorLaunchRequest, LaunchHolding, LaunchIdentity};
use codepuppy_platform::crypto::encode_base64;
use codepuppy_platform::proxy::{
    EgressDecision, EgressDecisionPort, EgressProxyHost, EgressRequestContext, EgressTarget, GateVerdict, ProxyFence,
};
use codepuppy_platform::{EndState, OsSecretSource};
use codepuppy_storage::resolve_data_layout;
use serde_json::{Value, json};

use super::super::computer::{ComputerDriver, DriverPlan};
use super::super::containers::{GONE_WITHIN, LinePipe};
use super::super::launches::{AskingLaunch, ConnectorPrograms, Launches, Proxied};
use super::super::pinned_files::PinnedFiles;
use super::*;
use crate::runtime::Crew;

#[path = "../support/docker.rs"]
mod docker;
#[path = "../support/local_app.rs"]
mod local_app;

use docker::{Container, Does, PlayedDocker, State, calendar};
use local_app::LocalApps;

const IMAGE: &str = "someone/calendar@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HERE: &str = "docker.io/someone/calendar@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A stream to an engine that is played by the test.
struct Pipe {
    told: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    asks: Mutex<mpsc::Receiver<Vec<u8>>>,
    asked: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
}

impl LinePipe for Pipe {
    fn channel(&self) -> u32 {
        5
    }

    fn send(&self, bytes: &[u8]) -> bool {
        lock(&self.told).as_ref().is_some_and(|told| told.send(bytes.to_vec()).is_ok())
    }

    fn receive(&self) -> Option<Vec<u8>> {
        lock(&self.asks).recv().ok()
    }

    fn close(&self) {
        *lock(&self.told) = None;
        *lock(&self.asked) = None;
    }
}

/// The engine's end of it.
struct Engine {
    pipe: Arc<Pipe>,
    hears: mpsc::Receiver<Vec<u8>>,
}

impl Engine {
    fn new() -> Self {
        let ((told, hears), (asked, asks)) = (mpsc::channel(), mpsc::channel());
        let pipe = Pipe { told: Mutex::new(Some(told)), asks: Mutex::new(asks), asked: Mutex::new(Some(asked)) };
        Self { pipe: Arc::new(pipe), hears }
    }

    fn says(&self, line: &str) {
        lock(&self.pipe.asked).as_ref().unwrap().send(format!("{line}\n").into_bytes()).unwrap();
    }

    /// The next line, whatever parts it comes in.
    fn hears(&self) -> String {
        let mut line = Vec::new();
        while !line.ends_with(b"\n") {
            line.extend(self.hears.recv_timeout(Duration::from_secs(20)).expect("a line"));
        }
        String::from_utf8(line).unwrap().trim_end().to_owned()
    }

    /// Everything until the stream ends.
    fn hears_out(&self) -> String {
        String::from_utf8(self.hears.iter().flatten().collect()).unwrap()
    }
}

/// A folder of the test, with the launches of an engine in front of a Docker that listens in it.
struct Bench {
    folder: PathBuf,
    opened: Arc<AtomicUsize>,
}

impl Bench {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("cp-reach-{name}-{}", std::process::id()));
        fs::remove_dir_all(&folder).ok();
        fs::create_dir_all(folder.join("data")).unwrap();
        Self { folder: fs::canonicalize(folder).unwrap(), opened: Arc::default() }
    }

    fn socket(&self) -> PathBuf {
        self.folder.join("docker.sock")
    }

    /// Docker counts as opened by `opens`, and as installed when it lies among the applications of the folder.
    fn reach(&self, opens: impl Fn() -> bool + Send + Sync + 'static) -> Arc<LocalReach> {
        let count = Arc::clone(&self.opened);
        let opens = move || {
            count.fetch_add(1, Ordering::SeqCst);
            opens()
        };
        LocalReach::new(DockerPlan::at(vec![self.socket()], Box::new(opens), self.folder.join("Applications")))
    }

    fn launches(&self, reach: Arc<LocalReach>) -> Launches {
        self.launches_through(None, reach)
    }

    fn launches_through(&self, proxied: Option<Proxied>, reach: Arc<LocalReach>) -> Launches {
        let layout =
            DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(self.folder.join("data")).unwrap() };
        let files = PinnedFiles::new(PathBuf::new(), &resolve_data_layout(&layout).unwrap(), None);
        let computer = ComputerDriver::new(DriverPlan::of(PathBuf::new(), PathBuf::new(), None), || false, None);
        Launches::new(Arc::new(files), None, PathBuf::new(), proxied, computer, reach)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.folder).ok();
    }
}

fn identity(attempt: &str) -> LaunchIdentity {
    LaunchIdentity { directory: "/work".into(), server: "calendar".into(), attempt: attempt.into() }
}

/// Asks for the container of `attempt`, whose lines go to `engine`, as a use in a chat does.
fn contain(launches: &Launches, attempt: &str, engine: &Engine) -> ConnectorLaunchReply {
    contain_beside(launches, attempt, engine, true, &|_| false)
}

fn contain_beside(
    launches: &Launches,
    attempt: &str,
    engine: &Engine,
    is_asked_for: bool,
    may_write: &dyn Fn(&Path) -> bool,
) -> ConnectorLaunchReply {
    let start = json!({ "image": IMAGE, "args": ["--stdio"], "environment": { "KEY": "FAKE-key" } });
    let asked = ConnectorLaunchRequest::ContainerStart {
        identity: identity(attempt),
        start: serde_json::from_value(start).unwrap(),
        asked: is_asked_for,
    };
    let opens = || Some(Arc::clone(&engine.pipe) as Arc<dyn LinePipe>);
    launches.awaits_container(&identity(attempt));
    launches.answer(&asked, &AskingLaunch { programs: &|_| None, report: Arc::new(|_| {}), may_write, opens: &opens })
}

fn is_started(reply: &ConnectorLaunchReply) -> bool {
    matches!(reply, ConnectorLaunchReply::Container { channel_id: 5, .. })
}

/// What the engine is told of a start that did not come to be.
fn why(reply: ConnectorLaunchReply) -> Value {
    let ConnectorLaunchReply::Failed(why) = reply else { panic!("{reply:?}") };
    serde_json::from_str(&why).unwrap()
}

fn has_image(state: &mut State) {
    state.images.insert(HERE.to_owned());
}

fn asked(method: &str, id: u32) -> String {
    let params = json!({ "protocolVersion": "2025-06-18", "name": "ask_day" });
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

#[test]
fn a_connector_in_a_container_is_fetched_started_used_and_leaves_nothing_behind() {
    let bench = Bench::new("used");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    let launches = bench.launches(bench.reach(|| false));
    let engine = Engine::new();
    assert!(is_started(&contain(&launches, "one", &engine)));
    {
        let state = docker.state();
        assert!(state.images.contains(HERE));
        let [container] = &*state.containers.values().collect::<Vec<_>>() else { panic!("{:?}", state.containers) };
        let made = &container.body;
        assert_eq!(
            (&made["Image"], &made["Cmd"], &made["Env"]),
            (&json!(HERE), &json!(["--stdio"]), &json!(["KEY=FAKE-key"]))
        );
        let [network] = &*state.networks.values().collect::<Vec<_>>() else { panic!("{:?}", state.networks) };
        assert_eq!((&network["Internal"], &network["Name"]), (&json!(true), &made["HostConfig"]["NetworkMode"]));
    }
    engine.says(&asked("tools/list", 1));
    let listed: Value = serde_json::from_str(&engine.hears()).unwrap();
    assert_eq!(listed["result"]["tools"][0]["name"], "ask_day");
    engine.says(&asked("tools/call", 2));
    assert!(engine.hears().contains("Thursday"));

    launches.ended(LaunchHolding::Container, &identity("one"));
    // Nobody hears how one ended that was given back.
    assert_eq!(engine.hears_out(), "");
    docker.until("nothing is left", |state| state.containers.is_empty() && state.networks.is_empty());

    // The image is here now. An engine that ends takes its containers with it before it counts as gone.
    let engine = Engine::new();
    assert!(is_started(&contain(&launches, "two", &engine)));
    assert_eq!(launches.close(), EndState::Ended);
    assert!(docker.is_empty());
    let fetched = docker.state().log.iter().filter(|asked| asked.contains("/images/create")).count();
    assert_eq!((fetched, bench.opened.load(Ordering::SeqCst)), (1, 0));
}

/// Lets everything out.
struct Open;

impl EgressDecisionPort for Open {
    fn decide(&self, _context: &EgressRequestContext, _target: &EgressTarget) -> EgressDecision {
        EgressDecision::Allow
    }
}

/// A proxy on this computer, and the connectors that leave by it.
fn proxied(bench: &Bench) -> (Arc<EgressProxyHost>, Launches) {
    let fence = ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
    let proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence));
    let by = Proxied { proxy: Arc::clone(&proxy), port: 4711, fence };
    (proxy, bench.launches_through(Some(by), bench.reach(|| false)))
}

/// Begins the start `attempt`: where its container leaves, and what it asks the proxy for there.
fn way_out_of(launches: &Launches, attempt: &str) -> (String, String) {
    let begin = ConnectorLaunchRequest::BeginEgress { identity: identity(attempt) };
    let by = AskingLaunch { programs: &|_| None, report: Arc::new(|_| {}), may_write: &|_| false, opens: &|| None };
    let ConnectorLaunchReply::WayOut(way_out) = launches.answer(&begin, &by) else { panic!() };
    let way_out = serde_json::to_value(way_out).unwrap();
    let own =
        way_out["proxyEnvironment"]["HTTPS_PROXY"].as_str().unwrap().replace("127.0.0.1:4711", "codepuppy-relay:3128");
    assert!(own.starts_with("http://cp:"));
    let user = encode_base64(own.strip_prefix("http://").unwrap().split_once('@').unwrap().0.as_bytes());
    let head = format!("CONNECT example.com:443 HTTP/1.1\r\nProxy-Authorization: Basic {user}\r\n\r\n");
    (own, head)
}

/// The network of a connector leads nowhere but to the proxy, under the credential of its own start, which ends with it.
#[test]
fn a_connector_in_a_container_leaves_as_every_other_does() {
    let bench = Bench::new("leaves");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    let (proxy, launches) = proxied(&bench);
    let (own, head) = way_out_of(&launches, "one");
    let leaves = || proxy.admit(head.as_bytes(), &Open);

    assert!(is_started(&contain(&launches, "one", &Engine::new())));
    {
        let state = docker.state();
        assert_eq!(state.images.len(), 2, "the relay is an image, too");
        let of = |role: &str| {
            let mut found = state.containers.iter();
            found.find(|(_, container)| container.body["Labels"]["codepuppy.connector.role"] == role).unwrap()
        };
        let (relay_id, relay) = of("relay");
        assert_eq!(
            relay.body["Cmd"].as_array().unwrap()[5..],
            [json!("nc"), json!("host.docker.internal"), json!("4711")]
        );
        assert!(relay.is_running);
        let [network] = &*state.networks.values().collect::<Vec<_>>() else { panic!("{:?}", state.networks) };
        assert_eq!((&network["Joined"]["Container"], &network["Internal"]), (&json!(relay_id), &json!(true)));
        let variables = of("connector").1.body["Env"].as_array().unwrap().clone();
        assert!(variables.contains(&json!(format!("HTTPS_PROXY={own}"))), "the credential of this start");
        assert_eq!(variables.len(), 5);
    }
    let GateVerdict::Tunnel { lease, target, .. } = leaves() else { panic!("{:?}", leaves()) };
    let held = proxy.open_tunnel(lease, &target).unwrap();
    // Switched off, it has no way out from that moment on, also while its container is still being taken away.
    launches.ended(LaunchHolding::Egress, &identity("one"));
    assert!(matches!(leaves(), GateVerdict::Refuse(_)), "{:?}", leaves());
    assert!(!proxy.tunnel_live(held), "nor by what it held open");
    assert_eq!(launches.close(), EndState::Ended);
    assert!(docker.is_empty());
    let gone: Vec<_> = docker.state().log.iter().filter(|asked| asked.starts_with("DELETE")).cloned().collect();
    let [connector, relay, network] = &*gone else { panic!("{gone:?}") };
    assert!(connector.contains("container") && relay.contains("container") && network.contains("networks"));
}

/// Also when its container was gone and another had started before the engine gave the way out back.
#[test]
fn the_way_out_of_a_container_that_is_gone_ends_whatever_started_since() {
    let bench = Bench::new("gone-first");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    let (proxy, launches) = proxied(&bench);
    let (_, head) = way_out_of(&launches, "one");
    assert!(is_started(&contain(&launches, "one", &Engine::new())));
    launches.ended(LaunchHolding::Container, &identity("one"));
    docker.until("it is gone", |state| state.containers.is_empty() && state.networks.is_empty());
    let until = Instant::now() + Duration::from_secs(20);
    while launches.contains("/work", "calendar") {
        assert!(Instant::now() < until, "it is still held");
        std::thread::sleep(Duration::from_millis(5));
    }
    let (_, of_the_next) = way_out_of(&launches, "two");
    assert!(is_started(&contain(&launches, "two", &Engine::new())));
    launches.ended(LaunchHolding::Egress, &identity("one"));
    let leaves = |head: &str| matches!(proxy.admit(head.as_bytes(), &Open), GateVerdict::Tunnel { .. });
    assert_eq!((leaves(&head), leaves(&of_the_next)), (false, true));
}

#[test]
fn a_container_that_ends_says_how_and_what_it_complained_of() {
    let bench = Bench::new("ends");
    let docker = PlayedDocker::at(&bench.socket(), |_, line| match line {
        "" => vec![Does::Writes("no message \0 of its own".into()), Does::Complains(format!("{}é", "x".repeat(1200)))],
        _ => vec![Does::Complains("the key is wrong".into()), Does::Ends(3)],
    });
    docker.change(has_image);
    let launches = bench.launches(bench.reach(|| false));
    let engine = Engine::new();
    assert!(is_started(&contain(&launches, "one", &engine)));
    assert_eq!(engine.hears(), "no message  of its own");
    engine.says("anything");
    let last = engine.hears_out();
    let ended: Value = serde_json::from_str(last.strip_prefix('\0').unwrap()).unwrap();
    assert_eq!(ended["exitCode"], 3);
    let complained = ended["stderrTail"].as_str().unwrap();
    assert_eq!(complained.chars().count(), 1000);
    assert!(complained.ends_with("xé\nthe key is wrong\n"), "{complained}");
    docker.until("nothing is left", |state| state.containers.is_empty() && state.networks.is_empty());
}

#[test]
fn docker_is_missed_opened_once_for_all_and_found_without_a_new_start_of_this_app() {
    let bench = Bench::new("opens");
    let (socket, playing) = (bench.socket(), Arc::new(Mutex::new(None)));
    let (can_open, played) = (Arc::new(AtomicUsize::new(0)), Arc::clone(&playing));
    let may_open = Arc::clone(&can_open);
    let launches = bench.launches(bench.reach(move || {
        if may_open.load(Ordering::SeqCst) == 0 {
            return false;
        }
        let docker = PlayedDocker::at(&socket, calendar);
        docker.change(|state| state.is_starting = true);
        *lock(&played) = Some(docker);
        true
    }));
    assert_eq!(why(contain(&launches, "one", &Engine::new())), json!({ "kind": "docker", "state": "not-installed" }));
    assert_eq!(bench.opened.load(Ordering::SeqCst), 0);

    // The user installs it, and it cannot be opened: that is said at once.
    docker::installed_in(&bench.folder.join("Applications"));
    let begun = Instant::now();
    assert_eq!(why(contain(&launches, "two", &Engine::new())), json!({ "kind": "docker", "state": "not-running" }));
    assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());

    // The engine looks once more before a connector that failed for it is used: is one there now?
    let is_there = || {
        let app = json!({ "bundleId": "com.docker.docker" });
        let asked = ConnectorLaunchRequest::AppEndpoints {
            identity: identity("two"),
            app: serde_json::from_value(app).unwrap(),
        };
        let programs = |_: &LaunchIdentity| Some(ConnectorPrograms { is_contained: true, ..Default::default() });
        let by = AskingLaunch { programs: &programs, report: Arc::new(|_| {}), may_write: &|_| false, opens: &|| None };
        let ConnectorLaunchReply::AppEndpoints(places) = launches.answer(&asked, &by) else { panic!() };
        assert!(places.loopback_ports.is_empty());
        places.unix_sockets
    };
    assert_eq!(is_there(), Vec::<String>::new());

    can_open.store(1, Ordering::SeqCst);
    thread::scope(|scope| {
        let waiting = ["three", "four"].map(|attempt| scope.spawn(|| contain(&launches, attempt, &Engine::new())));
        while lock(&playing).is_none() {
            thread::sleep(Duration::from_millis(10));
        }
        // One of them is not waited for any more: it ends, and nothing is made for it.
        launches.ended(LaunchHolding::Container, &identity("four"));
        let [three, four] = waiting;
        assert_eq!(why(four.join().unwrap())["kind"], "unknown");
        lock(&playing).as_ref().unwrap().change(|state| state.is_starting = false);
        assert!(is_started(&three.join().unwrap()));
    });
    assert_eq!(bench.opened.load(Ordering::SeqCst), 2, "once in vain, and once for both");
    assert_eq!(is_there(), [bench.socket().to_str().unwrap()]);
    assert_eq!(launches.close(), EndState::Ended);
    let state = lock(&playing);
    assert!(state.as_ref().unwrap().is_empty());
}

/// A start may be given back at any moment, and an image may take minutes.
#[test]
fn a_start_nobody_wants_any_more_ends_and_what_docker_made_meanwhile_goes_too() {
    for (holds, made) in [("images/create", false), ("containers/create", true), ("attach", true)] {
        let bench = Bench::new("given-back");
        let docker = PlayedDocker::at(&bench.socket(), calendar);
        docker.change(|state| {
            state.holds = Some(holds);
            if made {
                has_image(state);
            }
        });
        let launches = bench.launches(bench.reach(|| false));
        thread::scope(|scope| {
            let starting = scope.spawn(|| contain(&launches, "one", &Engine::new()));
            docker.until(holds, |state| state.log.iter().any(|asked| asked.contains(holds)));
            launches.ended(LaunchHolding::Container, &identity("one"));
            if holds == "containers/create" {
                thread::sleep(Duration::from_millis(300));
                assert!(!starting.is_finished(), "nobody knows yet whether there is one");
                docker.change(|state| state.holds = None);
            }
            assert_eq!(why(starting.join().unwrap())["kind"], "unknown", "{holds}");
        });
        docker.change(|state| state.holds = None);
        assert!(docker.is_empty(), "{holds}: {:?}", docker.state().log);
        // Asked for again, it is there.
        assert!(is_started(&contain(&launches, "two", &Engine::new())), "{holds}");
        assert_eq!(launches.close(), EndState::Ended);
    }
}

/// A server that knows no newer protocol ends when it is asked for one, and the engine starts it once more under the
/// same name: the one before it may not be gone yet then.
#[test]
fn a_start_is_asked_for_again_once_its_container_was_given_back() {
    let bench = Bench::new("again");
    let docker = PlayedDocker::at(&bench.socket(), |_, line| match line {
        "" => Vec::new(),
        _ => vec![Does::Ends(1)],
    });
    docker.change(has_image);
    let launches = bench.launches(bench.reach(|| false));
    let first = Engine::new();
    assert!(is_started(&contain(&launches, "one", &first)));
    first.says("server/discover");
    assert!(first.hears_out().contains("\"exitCode\":1"));
    launches.ended(LaunchHolding::Container, &identity("one"));
    let second = Engine::new();
    assert!(is_started(&contain(&launches, "one", &second)));
    docker.until("only the second is left", |state| state.containers.len() == 1);
    assert!(launches.contains("/work", "calendar") && !launches.contains("/work", "other"));
    // Taking the first one away left the second one its place: it is given back by the same name.
    assert_eq!(launches.close(), EndState::Ended);
    assert_eq!(second.hears_out(), "");
    assert!(docker.is_empty());
    assert!(!launches.contains("/work", "calendar"));
}

/// Docker does not take a container away: it says that it could not, or nothing at all. The engine is not waited for
/// longer than this app stays for that, and is not over before Docker did it the next time it is asked.
#[test]
fn a_container_that_docker_does_not_take_away_is_there_until_it_has() {
    let bench = Bench::new("kept");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    docker.change(has_image);
    let launches = bench.launches(bench.reach(|| false));
    let begins: [fn(&mut State); 2] = [|state| state.keeps_all = true, |state| state.holds = Some("/containers/json")];
    for (attempt, begins) in ["one", "two"].into_iter().zip(begins) {
        assert!(is_started(&contain(&launches, attempt, &Engine::new())));
        docker.change(begins);
        let asked = Instant::now();
        let first = launches.close();
        let waited = asked.elapsed();
        let again = launches.close();
        assert_eq!((first, again), (EndState::StillThere, EndState::StillThere), "{attempt}");
        assert!((GONE_WITHIN..GONE_WITHIN + Duration::from_secs(4)).contains(&waited), "{waited:?}");
        assert!(launches.contains("/work", "calendar") && !docker.is_empty());
        docker.change(|state| (state.keeps_all, state.holds) = (false, None));
        let until = Instant::now() + Duration::from_secs(20);
        while launches.close() != EndState::Ended {
            assert!(Instant::now() < until, "{attempt}: {:?}", docker.state().log);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(docker.is_empty(), "{attempt}");
    }
}

/// Docker takes in what it is to make and never says what came of it. The engine that asked is over all the same, with
/// nothing of the start left, and what Docker makes of it later goes as well.
#[test]
fn a_start_docker_never_answers_is_over_with_its_engine_and_what_comes_of_it_later_goes_too() {
    for (holds, makes) in [("/networks/create", 1), ("/containers/create", 2), ("/start", 2)] {
        let bench = Bench::new("silent");
        let docker = PlayedDocker::at(&bench.socket(), calendar);
        docker.change(|state| {
            has_image(state);
            state.holds = Some(holds);
        });
        let launches = bench.launches(bench.reach(|| false));
        thread::scope(|scope| {
            let starting = scope.spawn(|| contain(&launches, "one", &Engine::new()));
            docker.until(holds, |state| state.log.iter().any(|asked| asked.contains(holds)));
            let (asked, ended) = (Instant::now(), launches.close());
            let (waited, is_empty) = (asked.elapsed(), docker.is_empty());
            let again = launches.close();
            let until = Instant::now() + Duration::from_secs(2);
            while !starting.is_finished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(10));
            }
            let is_answered = starting.is_finished();
            docker.change(|state| state.holds = None);
            assert_eq!(why(starting.join().unwrap())["kind"], "unknown", "{holds}");
            assert_eq!((ended, again), (EndState::Ended, EndState::Ended), "{holds}");
            assert!(is_empty && is_answered && waited < GONE_WITHIN, "{holds}: {waited:?}");
        });
        docker.until("it made it after all, and that is gone", |state| {
            state.count == makes && state.containers.is_empty() && state.networks.is_empty()
        });
        assert!(!launches.contains("/work", "calendar"), "{holds}");
    }
}

/// The place Docker listens at is gone for a while, and Docker is not. Nobody knows what became of the container then:
/// it counts as there, and goes once Docker is within reach again.
#[test]
fn a_container_is_not_over_because_its_docker_is_out_of_reach() {
    let bench = Bench::new("away");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    docker.change(has_image);
    let launches = bench.launches(bench.reach(|| false));
    assert!(is_started(&contain(&launches, "one", &Engine::new())));
    let aside = bench.folder.join("aside.sock");
    fs::rename(bench.socket(), &aside).unwrap();
    let away = (launches.close(), launches.close(), launches.contains("/work", "calendar"), docker.is_empty());
    fs::rename(&aside, bench.socket()).unwrap();
    assert_eq!(away, (EndState::StillThere, EndState::StillThere, true, false));
    let until = Instant::now() + Duration::from_secs(20);
    while launches.close() != EndState::Ended {
        assert!(Instant::now() < until, "{:?}", docker.state().log);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(docker.is_empty() && !launches.contains("/work", "calendar"));
}

/// What the user did to Docker lasts. The first start that needs it opens it; once they closed it, a start the engine
/// makes by itself does not, and the next use of the connector does. A question that was on its way as Docker quit may
/// never hear anything: then the start before counts as there for as long as an answer is waited for, and is over after.
#[test]
fn docker_that_the_user_closed_is_opened_by_a_use_and_by_nothing_else() {
    let quits: [fn(PlayedDocker) -> State; 2] = [PlayedDocker::quits, PlayedDocker::quits_and_loses_one];
    for (name, quits) in ["closed", "closed-and-lost"].into_iter().zip(quits) {
        let bench = Bench::new(name);
        docker::installed_in(&bench.folder.join("Applications"));
        let (socket, playing) = (bench.socket(), Arc::new(Mutex::new(None)));
        let played = Arc::clone(&playing);
        let launches = bench.launches(bench.reach(move || {
            let docker = PlayedDocker::at(&socket, calendar);
            docker.change(has_image);
            *lock(&played) = Some(docker);
            true
        }));
        let by_itself = |attempt| contain_beside(&launches, attempt, &Engine::new(), false, &|_| false);
        let opened = || bench.opened.load(Ordering::SeqCst);
        assert!(is_started(&by_itself("first")));
        assert_eq!(opened(), 1, "nobody closed it before");

        let docker = lock(&playing).take().unwrap();
        let _lost = quits(docker).lost;
        for attempt in ["again", "and again"] {
            assert_eq!(why(by_itself(attempt)), json!({ "kind": "docker", "state": "not-running" }));
        }
        assert_eq!(opened(), 1, "it stays closed");
        assert!(is_started(&contain(&launches, "used", &Engine::new())));
        assert_eq!(opened(), 2);
        let until = Instant::now() + Duration::from_secs(20);
        while launches.close() != EndState::Ended {
            assert!(Instant::now() < until, "{name}: it is still held");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(lock(&playing).as_ref().unwrap().is_empty(), "{name}");
    }
}

/// Whether Docker is here could not be read. Nothing the engine does by itself opens it then; a use of the connector does.
#[test]
fn docker_that_may_not_be_here_is_opened_by_a_use_and_by_nothing_else() {
    use std::os::unix::fs::PermissionsExt;

    let bench = Bench::new("unclear");
    let applications = bench.folder.join("Applications");
    docker::installed_in(&applications);
    let described = applications.join("Docker.app/Contents/Info.plist");
    fs::set_permissions(&described, fs::Permissions::from_mode(0o000)).unwrap();
    let (socket, playing) = (bench.socket(), Arc::new(Mutex::new(None)));
    let played = Arc::clone(&playing);
    let launches = bench.launches(bench.reach(move || {
        let docker = PlayedDocker::at(&socket, calendar);
        docker.change(has_image);
        *lock(&played) = Some(docker);
        true
    }));
    let opened = || bench.opened.load(Ordering::SeqCst);
    let by_itself = is_started(&contain_beside(&launches, "by itself", &Engine::new(), false, &|_| false));
    let before = opened();
    let used = is_started(&contain(&launches, "used", &Engine::new()));
    assert_eq!(((by_itself, before), (used, opened())), ((false, 0), (true, 1)));
    assert_eq!(launches.close(), EndState::Ended);
}

/// Docker keeps the containers it had when it was quit.
#[test]
fn what_was_running_when_docker_was_quit_goes_once_it_answers_again() {
    let bench = Bench::new("quit");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    docker.change(has_image);
    let launches = bench.launches(bench.reach(|| false));
    let engine = Engine::new();
    assert!(is_started(&contain(&launches, "one", &engine)));
    let kept = docker.quits();
    assert_eq!((kept.containers.len(), kept.networks.len()), (1, 1));
    engine.hears_out();
    let until = Instant::now() + Duration::from_secs(20);
    while launches.contains("/work", "calendar") {
        assert!(Instant::now() < until, "the engine still waits for it");
        thread::sleep(Duration::from_millis(10));
    }
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    docker.change(|state| *state = kept);
    assert!(is_started(&contain(&launches, "two", &Engine::new())));
    docker.until("only the new one is there", |state| state.containers.len() == 1 && state.networks.len() == 1);
    assert_eq!(launches.close(), EndState::Ended);
    assert!(docker.is_empty());
}

#[test]
fn an_image_that_does_not_come_and_a_docker_anybody_could_play_are_named() {
    let bench = Bench::new("refused");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    docker.change(|state| state.fetch_fails = Some("no route to host".to_owned()));
    let launches = bench.launches(bench.reach(|| false));
    let failed = why(contain(&launches, "one", &Engine::new()));
    assert_eq!(failed, json!({ "kind": "download", "detail": "docker.io/someone/calendar: no route to host" }));
    docker.change(|state| state.fetch_fails = None);
    let before = docker.state().log.len();
    let refused =
        why(contain_beside(&launches, "two", &Engine::new(), true, &|place| place.starts_with(&bench.folder)));
    assert!(refused["detail"].as_str().unwrap().contains("may write"), "{refused}");
    assert_eq!((docker.state().log.len(), bench.opened.load(Ordering::SeqCst)), (before, 0));
    assert!(is_started(&contain(&launches, "three", &Engine::new())));
    assert_eq!(launches.close(), EndState::Ended);
}

#[test]
fn what_a_process_that_is_gone_left_behind_goes_and_nothing_else() {
    let bench = Bench::new("sweep");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    let own = std::process::id();
    let born = codepuppy_platform::running_programs::born_at(own).unwrap();
    let labelled = |owner: Option<String>| {
        let mut labels = json!({ "codepuppy.connector.role": "connector" });
        if let Some(owner) = owner {
            labels["codepuppy.connector.owner"] = json!(owner);
        }
        json!({ "Labels": labels })
    };
    docker.change(|state| {
        has_image(state);
        for (id, owner) in [
            ("of-a-process-that-runs", Some(format!("{own}.{born}"))),
            ("of-an-unreadable-running-process", Some("1.5".to_owned())),
            ("of-an-earlier-one-of-its-number", Some(format!("{own}.{}", born - 1))),
            ("of-one-that-is-gone", Some("999999.5".to_owned())),
            ("of-nobody-we-know", Some("somebody".to_owned())),
            ("of-the-user", None),
        ] {
            let body = labelled(owner);
            state.networks.insert(format!("{id}-network"), body.clone());
            state.containers.insert(id.to_owned(), Container { body, is_running: true, code: None });
        }
    });
    let launches = bench.launches(bench.reach(|| false));
    // Nothing has to be started for that.
    launches.clean_up(&|_| false);
    docker.until("swept", |state| {
        !state.containers.contains_key("of-one-that-is-gone")
            && !state.containers.contains_key("of-an-earlier-one-of-its-number")
            && !state.networks.contains_key("of-one-that-is-gone-network")
            && !state.networks.contains_key("of-an-earlier-one-of-its-number-network")
    });
    assert_eq!(launches.close(), EndState::Ended);
    let state = docker.state();
    let left: Vec<_> = state.containers.keys().map(String::as_str).collect();
    assert_eq!(
        left,
        ["of-a-process-that-runs", "of-an-unreadable-running-process", "of-nobody-we-know", "of-the-user"]
    );
    assert_eq!(state.networks.len(), 4);
}

/// Red where what is left behind counts as looked for although nobody could look: it would stay for as long as this process
/// lives.
#[test]
fn what_is_left_behind_is_looked_for_again_where_nobody_could_look() {
    let bench = Bench::new("unswept");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    let (reach, host) = (bench.reach(|| false), Crew::new("test-host", 1));
    host.close();
    reach.containers.work_beside(host);
    let launches = bench.launches(reach);
    for look in 1..=2 {
        let before = docker.state().log.len();
        launches.clean_up(&|_| false);
        assert!(docker.state().log.len() > before, "{look}: Docker was not asked");
    }
    assert_eq!(launches.close(), EndState::Ended);
}

/// The host ends while Docker takes its time with what an earlier process left behind, and nothing of its own runs there. Red
/// where the end of the host does not know of that: Docker would be waited for behind its back, and nobody would tell.
#[test]
fn what_is_cleaned_up_as_the_host_ends_counts_as_its_work_and_comes_back_before_docker_answers() {
    let bench = Bench::new("swept-last");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    let labels = json!({ "codepuppy.connector.role": "connector", "codepuppy.connector.owner": "999999.5" });
    docker.change(|state| {
        let body = json!({ "Labels": labels });
        state.containers.insert("left".to_owned(), Container { body, is_running: true, code: None });
        state.holds = Some("/containers/left");
    });
    let (reach, host) = (bench.reach(|| false), Crew::new("test-host", 1));
    reach.containers.work_beside(host.clone());
    let launches = bench.launches(reach);
    launches.clean_up(&|_| false);
    docker.until("it is to go", |state| state.log.iter().any(|asked| asked == "DELETE /containers/left"));
    assert_eq!((launches.close(), host.at_work()), (EndState::Ended, 1), "no start is held, and this is at work");
    // Docker has longer than that to answer, and does not.
    assert_eq!(host.stop_until(Instant::now() + GONE_WITHIN), 0);
    assert!(!docker.is_empty());
    docker.change(|state| state.holds = None);
}

/// Red where a number says how many may run beside each other: the next connector would not start until another one ends,
/// however much room Docker has.
#[test]
fn a_container_starts_however_many_run_already() {
    let bench = Bench::new("many");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    docker.change(has_image);
    let reach = bench.reach(|| false);
    // Each stands for one that runs: its lines are handed on until it ends.
    let (runs, ends) = mpsc::channel::<()>();
    let ends = Arc::new(Mutex::new(ends));
    for _ in 0..256 {
        let ends = Arc::clone(&ends);
        assert!(reach.containers.crew.begin(move || _ = lock(&ends).recv(), |_| ()));
    }
    let launches = bench.launches(reach);
    let started = contain(&launches, "one", &Engine::new());
    drop(runs);
    assert!(is_started(&started), "{started:?}");
    assert_eq!(launches.close(), EndState::Ended);
    assert!(docker.is_empty());
}

/// Red where a container counts as started before anybody hands its lines on: it would run for good, and its connector would
/// never answer.
#[test]
fn a_container_nobody_can_hand_on_the_lines_of_is_no_start_and_leaves_nothing_behind() {
    let bench = Bench::new("nobody-hands-on");
    let docker = PlayedDocker::at(&bench.socket(), calendar);
    docker.change(has_image);
    let reach = bench.reach(|| false);
    reach.containers.crew.close();
    let launches = bench.launches(reach);
    let refused = why(contain(&launches, "one", &Engine::new()));
    assert!(refused["detail"].as_str().unwrap().contains("hand on"), "{refused}");
    docker.until("taken away", |state| state.containers.is_empty() && state.networks.is_empty());
    assert_eq!(launches.close(), EndState::Ended);
    assert!(docker.is_empty());
}

#[test]
fn a_connector_reaches_the_application_as_it_is_now() {
    let apps = LocalApps::new("reach");
    let bench = Bench::new("app");
    let identifier = LocalApps::identifier("reach");
    let reach = LocalReach::new(DockerPlan::at(Vec::new(), Box::new(|| false), apps.folder.join("Applications")));
    let launches = bench.launches(Arc::clone(&reach));
    let asked = ConnectorLaunchRequest::AppEndpoints {
        identity: identity("one"),
        app: serde_json::from_value(json!({ "bundleId": identifier })).unwrap(),
    };
    let is_written = Mutex::new(None::<PathBuf>);
    let may_write = |place: &Path| lock(&is_written).as_ref().is_some_and(|folder| place.starts_with(folder));
    let places = || {
        let by = AskingLaunch { programs: &|_| None, report: Arc::new(|_| {}), may_write: &may_write, opens: &|| None };
        let ConnectorLaunchReply::AppEndpoints(places) = launches.answer(&asked, &by) else { panic!() };
        (places.loopback_ports, places.unix_sockets)
    };
    let none = || (Vec::new(), Vec::new());
    let state = |expected: &[u16]| {
        let app = NeededApp { identifier: &identifier, name: "Played", ports: expected.to_vec() };
        reach.app_state(&app, &may_write).unwrap()
    };

    assert_eq!((places(), state(&[])), (none(), AppState::Missing));
    let bundle = apps.bundle("Applications", "Played", &identifier);
    assert_eq!((places(), state(&[])), (none(), AppState::Closed));
    // What the connector needs is not switched on in it.
    let silent = apps.open(&bundle, "silent", "off");
    assert_eq!((places(), state(&[])), (none(), AppState::Silent));
    apps.quit(silent);

    let opened = apps.open(&bundle, "opened", "0");
    let socket = apps.socket("opened").to_str().unwrap().to_owned();
    assert_eq!(places(), (vec![opened.port], vec![socket.clone()]));
    let AppState::Listens(now) = state(&[opened.port]) else { panic!() };
    assert_eq!((now.ports, now.sockets), ([opened.port].into(), [socket].into()));
    // Commands of the assistant could have put it there.
    *lock(&is_written) = Some(bundle.clone());
    assert_eq!((places(), state(&[])), (none(), AppState::Closed));
    *lock(&is_written) = None;
    apps.quit(opened);
    assert_eq!((places(), state(&[])), (none(), AppState::Closed));

    // Another program took the port the connector goes to.
    let other = apps.bundle("others", "Other", &LocalApps::identifier("other"));
    let port = apps.open(&other, "other", "0").port;
    let silent = apps.open(&bundle, "silent-again", "off");
    assert_eq!(state(&[port]), AppState::Displaced { port });
    apps.quit(silent);
}
