//! The connectors that run in a container. The engine asks for one from inside its fence; Docker is asked from out
//! here, for the image and the words of the installed package and for nothing else (design `connector-local-reach`
//! §4.4). What is asked and what the answers mean stands in [`codepuppy_extensions::container`].
//!
//! A start is held from before anything is made for it until nothing of it is left. Whoever gives it back only
//! says so: the thread that made its containers is the one that takes them away, once Docker answered the last
//! request to make one, or did not in time. What appears behind its back then is looked for by the labels of the start
//! for a while. What Docker did not take away it is asked for again at the next occasion; what a process of this app
//! could not have taken away any more is found by its labels the first time Docker answers the next one.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::pipe_frame::StreamCloseReason;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_engine::EngineStreamChannel;
use codepuppy_engine::sidecar_wire::{
    ConnectorLaunchFailure, ContainerStart, ContainerStarted, DockerFault, LaunchIdentity,
};
use codepuppy_extensions::container::{
    ContainerOwner, ContainerRun, ContainerWords, DOCKER_APP, DOCKER_NAME, DockerCall, DockerState, PinnedImage,
    RELAY_HOST, RELAY_PORT, exit_code, left_behind, made_id, may_open, refused, relay_image,
};
use codepuppy_platform::applications::Applications;
use codepuppy_platform::crypto::{OsSecretSource, mint_token};
use codepuppy_platform::docker::{
    AttachedContainer, ContainerInput, ContainerOutput, DockerAnswer, DockerEngine, docker_places, socket_at,
};
use codepuppy_platform::process::{EndState, LetGo, owner_presence};
use codepuppy_platform::proxy::proxy_address;
use codepuppy_platform::running_programs::this_process;
use serde::Serialize;

use super::host_crew;
use crate::runtime::Crew;

/// A Docker that runs answers at once.
const ANSWERS_WITHIN: Duration = Duration::from_secs(2);
/// Docker Desktop starts a whole system first.
const OPENS_WITHIN: Duration = Duration::from_secs(120);
const LOOKS_EVERY: Duration = Duration::from_secs(1);
/// Between two looks at whether somebody still waits.
const HEARS_WITHIN: Duration = Duration::from_millis(100);
/// A container whose output has ended is about to be gone.
const ENDS_WITHIN: Duration = Duration::from_secs(10);
/// How long this app stays for what it made.
pub(super) const GONE_WITHIN: Duration = Duration::from_secs(5);
/// How much of that Docker has left to say what came of its last request, once nobody wants that any more.
const SAID_WITHIN: Duration = Duration::from_secs(2);
/// How much of what a container complained of is told, as of any other connector.
const TOLD_CHARACTERS: usize = 1_000;
/// No message of a connector has this byte in it, so a line with it is the host's own.
const HOST_LINE: u8 = 0;

/// Where Docker is looked for, and how it is opened.
pub(super) struct DockerPlan {
    pub places: Vec<PathBuf>,
    pub applications: Arc<Applications>,
    /// `false` when the system did not begin to open it.
    pub opens: Box<dyn Fn() -> bool + Send + Sync>,
}

impl DockerPlan {
    /// The Docker of the user whose home is `home`.
    pub fn of(home: &Path) -> Self {
        let places = docker_places(home);
        let opens = Box::new(|| Applications::open_behind(DOCKER_APP));
        Self { places, applications: Arc::new(Applications::new(home)), opens }
    }

    /// A Docker that listens at `places` and is opened by `opens`, among the applications in `folder` and no others.
    pub fn at(places: Vec<PathBuf>, opens: Box<dyn Fn() -> bool + Send + Sync>, folder: PathBuf) -> Self {
        Self { places, applications: Arc::new(Applications::only_in(folder)), opens }
    }
}

/// Where the lines of one connector go to and come from.
pub(super) trait LinePipe: Send + Sync {
    /// By what the engine knows it.
    fn channel(&self) -> u32;
    /// Waits until all of `bytes` were taken. `false` once nobody takes any more.
    fn send(&self, bytes: &[u8]) -> bool;
    /// Waits for more. `None` once nothing more comes.
    fn receive(&self) -> Option<Vec<u8>>;
    fn close(&self);
}

impl LinePipe for EngineStreamChannel {
    fn channel(&self) -> u32 {
        self.channel_id()
    }

    fn send(&self, bytes: &[u8]) -> bool {
        Self::send(self, bytes).is_ok()
    }

    fn receive(&self) -> Option<Vec<u8>> {
        self.recv().ok()
    }

    fn close(&self) {
        Self::close(self, StreamCloseReason::Eof);
    }
}

/// What a start of a container needs of the engine that asks for it.
pub(super) struct ContainerSurroundings<'a> {
    /// Whether somebody waits for it.
    pub is_asked_for: bool,
    /// Whether what runs in its fence may put something at a place.
    pub may_write: &'a dyn Fn(&Path) -> bool,
    /// The port of the proxy it leaves by and the credential of this start. `None` when it does not leave.
    pub leaves_by: Option<(u16, Redacted<String>)>,
    pub opens: &'a dyn Fn() -> Option<Arc<dyn LinePipe>>,
}

/// One start.
#[derive(Default)]
struct Held {
    /// Since when nobody wants it any more.
    given_back: OnceLock<Instant>,
    /// Something of it may run: it is gone once that was taken away.
    is_made: AtomicBool,
    /// Where its container reads, once it runs.
    input: Mutex<Option<ContainerInput>>,
}

impl Held {
    fn is_wanted(&self) -> bool {
        self.given_back.get().is_none()
    }

    fn give_back(&self) {
        self.given_back.set(Instant::now()).ok();
        if let Some(input) = &*lock(&self.input) {
            input.cut();
        }
    }

    /// Whether Docker is waited for, which is to make something for it.
    fn waits(&self) -> bool {
        self.given_back.get().is_none_or(|since| since.elapsed() < SAID_WITHIN)
    }

    /// Notes where its container reads. `false` when it was given back before.
    fn reads_at(&self, input: ContainerInput) -> bool {
        let mut kept = lock(&self.input);
        *kept = self.is_wanted().then_some(input);
        kept.is_some()
    }
}

/// Why there is no container.
enum NotMade {
    /// Nobody wants it any more.
    GivenBack,
    Failed(ConnectorLaunchFailure),
}

impl NotMade {
    fn unknown(why: impl Into<String>) -> Self {
        Self::Failed(ConnectorLaunchFailure::Unknown { detail: why.into() })
    }

    fn docker(state: DockerFault) -> Self {
        Self::Failed(ConnectorLaunchFailure::Docker { state })
    }
}

/// What was made for a start by the time it ended well.
struct Running {
    id: String,
    output: AttachedContainer,
    input: ContainerInput,
}

/// The containers of this app.
pub(super) struct Containers {
    plan: DockerPlan,
    owner: ContainerOwner,
    /// Until when Docker may take that somebody is waiting for to open.
    opening: Mutex<Option<Instant>>,
    /// Docker was open at some time in the life of this process.
    has_answered: AtomicBool,
    /// What is left of earlier processes was looked for, or is being looked for.
    is_swept: AtomicBool,
    /// What Docker did not take away when it was asked to.
    left: Arc<LetGo>,
    held: Mutex<Vec<(LaunchIdentity, Arc<Held>)>>,
    /// One of them is gone.
    fewer: Condvar,
    /// Hands on the lines of each while it runs. It ends as its container does, which is waited for ([`Self::wait_gone`]).
    pub(super) crew: Crew,
    /// Does what no start waits for, once the composition handed it over.
    host: OnceLock<Crew>,
}

/// Each start that is held brings the place of whoever hands on its lines and takes it along, so there are never more than
/// that. How many a user has is up to them and their Docker: no number here refuses one.
const ONE_FOR_EACH: usize = usize::MAX;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Containers {
    pub fn new(plan: DockerPlan) -> Arc<Self> {
        let (process, born) = this_process();
        Arc::new(Self {
            plan,
            owner: ContainerOwner { process, born: born.unwrap_or_default() },
            opening: Mutex::default(),
            has_answered: AtomicBool::new(false),
            // Where no process can be told from a later one of its number, one that runs would lose its own.
            is_swept: AtomicBool::new(born.is_none()),
            left: Arc::default(),
            held: Mutex::default(),
            fewer: Condvar::new(),
            crew: Crew::new("codepuppy-container", ONE_FOR_EACH),
            host: OnceLock::new(),
        })
    }

    /// Hands over who looks for what earlier processes left behind, once, before anybody asks for Docker: the crew of the
    /// host, whose end ends that, waits for it and tells when it did not come back.
    pub fn work_beside(&self, crew: Crew) {
        self.host.set(crew).ok();
    }

    /// `identity` is about to ask for its container. From here on it can be given back. It may ask again once it
    /// gave one back: a server that knows no newer protocol ends when it is asked for one, and is started anew.
    pub fn awaits(&self, identity: &LaunchIdentity) {
        let mut held = lock(&self.held);
        if !held.iter().any(|(of, start)| of == identity && start.is_wanted()) {
            held.push((identity.clone(), Arc::default()));
        }
    }

    /// Whether something is made or runs for one of the identities `is_it` picks, or is not gone yet.
    pub fn holds(&self, is_it: impl Fn(&LaunchIdentity) -> bool) -> bool {
        lock(&self.held).iter().any(|(identity, _)| is_it(identity))
    }

    /// Nobody wants what the identities `is_it` picks were started for any more.
    pub fn give_back(&self, is_it: impl Fn(&LaunchIdentity) -> bool) {
        lock(&self.held).iter().filter(|(identity, _)| is_it(identity)).for_each(|(_, start)| start.give_back());
    }

    /// Waits until nothing of those `is_it` picks is left, for as long as this app stays for what was given back.
    pub fn wait_gone(&self, is_it: impl Fn(&LaunchIdentity) -> bool) -> EndState {
        self.left.tell_aside();
        let mut held = lock(&self.held);
        loop {
            let ours = held.iter().filter(|(identity, _)| is_it(identity));
            let Some(last) = ours.map(|(_, start)| start.given_back.get()).max() else { return EndState::Ended };
            let left = last.map_or(Duration::ZERO, |since| GONE_WITHIN.saturating_sub(since.elapsed()));
            if left.is_zero() {
                return EndState::StillThere;
            }
            held = self.fewer.wait_timeout(held, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn is_gone(&self, start: &Arc<Held>) {
        lock(&self.held).retain(|(_, held)| !Arc::ptr_eq(held, start));
        self.fewer.notify_all();
    }

    /// Runs the container `asked` for `identity`, which was [announced](Self::awaits), and hands its lines on until
    /// one side ends. It takes as long as Docker does: one that is not open is opened, and an image that is not
    /// here is fetched.
    pub fn start(
        self: &Arc<Self>,
        identity: &LaunchIdentity,
        asked: &ContainerStart,
        around: &ContainerSurroundings<'_>,
    ) -> Result<(ContainerStarted, u32), ConnectorLaunchFailure> {
        let given_back = || ConnectorLaunchFailure::Unknown { detail: "given back meanwhile".into() };
        let last = lock(&self.held).iter().rfind(|(of, _)| of == identity).map(|(_, start)| Arc::clone(start));
        let held = last.ok_or_else(given_back)?;
        self.run(&held, asked, around).map_err(|why| {
            if !held.is_made.load(Ordering::SeqCst) {
                self.is_gone(&held);
            }
            match why {
                NotMade::GivenBack => given_back(),
                NotMade::Failed(failure) => failure,
            }
        })
    }

    fn run(
        self: &Arc<Self>,
        held: &Arc<Held>,
        asked: &ContainerStart,
        around: &ContainerSurroundings<'_>,
    ) -> Result<(ContainerStarted, u32), NotMade> {
        if !held.is_wanted() {
            return Err(NotMade::GivenBack);
        }
        let image = PinnedImage::parse(&asked.image).ok_or_else(|| NotMade::unknown("the image names no content"))?;
        let attempt = mint_token(&OsSecretSource).map_err(|error| NotMade::unknown(error.to_string()))?;
        let attempt: String = attempt.expose_secret().chars().take(32).collect();
        let run = ContainerRun { attempt, owner: self.owner };
        let docker = self.ready(held, around)?;
        held.is_made.store(true, Ordering::SeqCst);
        let ended = Making { docker: &docker, held, run: &run }.connector(&image, asked, around).and_then(|running| {
            let pipe = (around.opens)().ok_or_else(|| NotMade::unknown("the engine takes no container"))?;
            Ok((running, pipe))
        });
        let (running, pipe) = match ended {
            Ok(made) => made,
            Err(why) => {
                self.take_away(docker, run, Arc::clone(held));
                return Err(why);
            }
        };
        let started = ContainerStarted { key: format!("container:{}", asked.image) };
        let channel = pipe.channel();
        let made = (Arc::clone(self), docker.clone(), run.clone(), Arc::clone(held), Arc::clone(&pipe));
        let (of, runs) = (Arc::clone(self), Arc::clone(held));
        let hands_on = move || {
            hand_on(&docker, &runs, running, &*pipe);
            of.take_away(docker, run, runs);
        };
        // What was made goes also where nobody hands its lines on, or not to their end.
        let goes = move |_| {
            let (of, docker, run, held, pipe) = made;
            pipe.close();
            of.take_away(docker, run, held);
        };
        if !self.crew.begin(hands_on, goes) {
            return Err(NotMade::unknown("nobody can hand on what it says now"));
        }
        Ok((started, channel))
    }

    /// Docker, once it answers. One that is installed and not open is opened behind what the user looks at, unless
    /// they closed it and nobody asks for this start.
    fn ready(self: &Arc<Self>, held: &Held, around: &ContainerSurroundings<'_>) -> Result<DockerEngine, NotMade> {
        let (state, docker) = self.look(around.may_write)?;
        if let Some(docker) = docker {
            return Ok(docker);
        }
        if state == DockerState::Missing {
            return Err(NotMade::docker(DockerFault::NotInstalled));
        }
        let until = {
            let mut opening = lock(&self.opening);
            match *opening {
                // Somebody is waiting for the same.
                Some(until) if until > Instant::now() => until,
                _ if may_open(state, around.is_asked_for, self.has_answered.load(Ordering::SeqCst))
                    && (self.plan.opens)() =>
                {
                    *opening.insert(Instant::now() + OPENS_WITHIN)
                }
                _ => return Err(NotMade::docker(DockerFault::NotRunning)),
            }
        };
        loop {
            let looks = Instant::now() + LOOKS_EVERY;
            while Instant::now() < looks {
                if !held.is_wanted() {
                    return Err(NotMade::GivenBack);
                }
                thread::sleep(HEARS_WITHIN);
            }
            if let (_, Some(docker)) = self.look(around.may_write)? {
                // Closed again, it is opened anew.
                *lock(&self.opening) = None;
                return Ok(docker);
            }
            if Instant::now() >= until {
                return Err(NotMade::docker(DockerFault::NotRunning));
            }
        }
    }

    /// Has what earlier processes left behind taken away, if a Docker answers. None is opened for that.
    pub fn clean_up(self: &Arc<Self>, may_write: &dyn Fn(&Path) -> bool) {
        if !self.is_swept.load(Ordering::SeqCst) {
            self.look(may_write).ok();
        }
    }

    /// How it is with Docker. None is opened for that.
    pub fn state(self: &Arc<Self>, may_write: &dyn Fn(&Path) -> bool) -> Option<DockerState> {
        self.look(may_write).ok().map(|(state, _)| state)
    }

    /// Where a Docker answers that a container could run in.
    pub fn answers_at(self: &Arc<Self>, may_write: &dyn Fn(&Path) -> bool) -> Option<String> {
        let (_, docker) = self.look(may_write).ok()?;
        docker?.socket().to_str().map(str::to_owned)
    }

    /// How it is with Docker, and Docker itself when it answers.
    fn look(
        self: &Arc<Self>,
        may_write: &dyn Fn(&Path) -> bool,
    ) -> Result<(DockerState, Option<DockerEngine>), NotMade> {
        let sockets = self.plan.places.iter().filter_map(|place| Some((place, socket_at(place)?)));
        let (reached, own): (Vec<_>, Vec<_>) = sockets.partition(|(place, real)| may_write(place) || may_write(real));
        let answers = |docker: &DockerEngine| {
            let said = docker.ask_within(&DockerCall::ping(), ANSWERS_WITHIN);
            said.is_ok_and(|said| said.status == 200 && said.body.trim_ascii() == b"OK")
        };
        let docker = own.iter().map(|(_, socket)| DockerEngine::at(socket.clone())).find(answers);
        if let Some(docker) = &docker {
            self.has_answered.store(true, Ordering::SeqCst);
            self.sweep(docker);
        } else if let ([], Some((place, _))) = (&*own, reached.first()) {
            // Whoever answers there may be anybody, and would be handed the secrets of the connector.
            let why = "Docker listens where commands of the assistant may write";
            return Err(NotMade::unknown(format!("{why}: {}", place.display())));
        }
        let is_installed = || self.plan.applications.is_installed(DOCKER_APP, DOCKER_NAME, |bundle| !may_write(bundle));
        Ok((DockerState::of(docker.is_some(), !own.is_empty(), is_installed), docker))
    }

    /// Takes away what was made for the start `held`, now or when Docker is asked again. The start is over then, or once
    /// the Docker it ran in quit: what that keeps of it runs no more. What Docker makes after that of a request it did
    /// not answer is looked for as well, and nobody starts it.
    fn take_away(self: &Arc<Self>, docker: DockerEngine, run: ContainerRun, held: Arc<Held>) {
        let of = Arc::clone(self);
        let ends = self.left.add(move || {
            let (runs_no_more, state) = docker.take_away(&run.whats_left(), |made| made, &|| true);
            if runs_no_more {
                of.is_gone(&held);
            }
            state
        });
        self.left.tell_for(ends, DockerEngine::LATE_WITHIN);
    }

    /// Takes away what could not be before, and what processes left behind that are gone, which is looked for
    /// once in the life of this one. What is still there of that as the host ends, the next one looks for.
    fn sweep(self: &Arc<Self>, docker: &DockerEngine) {
        self.left.tell_aside();
        if self.is_swept.swap(true, Ordering::SeqCst) {
            return;
        }
        let (of, unswept, docker) = (Arc::clone(self), Arc::clone(self), docker.clone());
        let host = self.host.get_or_init(host_crew);
        let ends = host.clone();
        let looks = move || {
            let of_the_gone = |made| left_behind(made, &owner_presence);
            let goes_on = || !ends.is_closed();
            let (_, state) = docker.take_away(&ContainerOwner::whats_left_of_all(), of_the_gone, &goes_on);
            of.is_swept.store(state == EndState::Ended, Ordering::SeqCst);
        };
        // Where nobody looks for it now, that is done the next time Docker answers.
        host.begin(looks, move |_| unswept.is_swept.store(false, Ordering::SeqCst));
    }
}

/// One start while its containers are made.
struct Making<'a> {
    docker: &'a DockerEngine,
    held: &'a Held,
    run: &'a ContainerRun,
}

impl Making<'_> {
    /// Asks for what is given up when nobody wants it any more.
    fn ask(&self, call: &DockerCall) -> Result<DockerAnswer, NotMade> {
        let answer = self.docker.ask(call, &|| self.held.is_wanted());
        if self.held.is_wanted() { answer.map_err(broken) } else { Err(NotMade::GivenBack) }
    }

    /// Has something made. The answer is waited for also when nobody wants it any more: it says what has to go.
    fn make(&self, call: &DockerCall, what: &str, done: u16) -> Result<DockerAnswer, NotMade> {
        let answer = self.docker.ask(call, &|| self.held.waits()).map_err(broken)?;
        if answer.status != done {
            return Err(NotMade::unknown(format!("{what}: {}", refused(answer.status, &answer.body))));
        }
        if self.held.is_wanted() { Ok(answer) } else { Err(NotMade::GivenBack) }
    }

    fn make_named(&self, call: &DockerCall, what: &str) -> Result<String, NotMade> {
        let answer = self.make(call, what, 201)?;
        made_id(&answer.body).ok_or_else(|| NotMade::unknown(format!("{what}: Docker names nothing")))
    }

    /// Has `image` on this computer.
    fn have(&self, image: &PinnedImage) -> Result<(), NotMade> {
        let known = self.ask(&image.is_here())?;
        match known.status {
            200 => return Ok(()),
            404 => {}
            status => return Err(NotMade::unknown(format!("image: {}", refused(status, &known.body)))),
        }
        let fetched = self.ask(&image.fetch())?;
        let failed = image.why_not_fetched(fetched.status, &fetched.body);
        failed.map_or(Ok(()), |detail| Err(NotMade::Failed(ConnectorLaunchFailure::Download { detail })))
    }

    fn connector(
        &self,
        image: &PinnedImage,
        asked: &ContainerStart,
        around: &ContainerSurroundings<'_>,
    ) -> Result<Running, NotMade> {
        let Self { docker, held, run } = self;
        self.have(image)?;
        let relay = match &around.leaves_by {
            Some((port, credential)) => {
                let relay = relay_image().ok_or_else(|| NotMade::unknown("the image of the relay names no content"))?;
                self.have(&relay)?;
                Some((run.make_relay(&relay, *port), proxy_address(RELAY_HOST, RELAY_PORT, Some(credential))))
            }
            None => None,
        };
        self.make(&run.make_network(), "network", 201)?;
        if let Some((relay, _)) = &relay {
            let id = self.make_named(relay, "relay")?;
            self.make(&run.join(&id), "relay on its network", 200)?;
            self.make(&DockerCall::start(&id), "relay start", 204)?;
        }
        let words = ContainerWords { args: asked.args.clone(), environment: asked.environment.clone() };
        let leaves_by = relay.as_ref().map(|(_, address)| address);
        let id = self.make_named(&run.make_connector(image, &words, leaves_by), "container")?;
        // Before it runs, so that nothing it says is lost.
        let output = docker.attach(&id, &|| held.is_wanted()).map_err(broken)?;
        let [input, cuts] = [output.input().map_err(broken)?, output.input().map_err(broken)?];
        self.make(&DockerCall::start(&id), "container start", 204)?;
        if held.reads_at(cuts) { Ok(Running { id, output, input }) } else { Err(NotMade::GivenBack) }
    }
}

fn broken(error: io::Error) -> NotMade {
    NotMade::unknown(format!("Docker: {error}"))
}

/// How a container ended, as the engine names the end of any other connector.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Ended {
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i64>,
    stderr_tail: String,
}

/// Hands on between the container and the engine until one of them ends, and tells the engine how it ended.
fn hand_on(docker: &DockerEngine, held: &Held, running: Running, pipe: &dyn LinePipe) {
    let Running { id, mut output, mut input } = running;
    let mut complained = Vec::new();
    thread::scope(|scope| {
        scope.spawn(|| {
            while let Some(bytes) = pipe.receive() {
                if input.write(&bytes).is_err() {
                    break;
                }
            }
            input.finish();
            // The engine has let it go, or it is gone: neither has a use for what it still does.
            held.give_back();
        });
        while let Ok(Some(written)) = output.read() {
            match written {
                ContainerOutput::Out(mut bytes) => {
                    bytes.retain(|byte| *byte != HOST_LINE);
                    if !pipe.send(&bytes) {
                        break;
                    }
                }
                ContainerOutput::Errors(bytes) => {
                    complained.extend(bytes);
                    // A character is four bytes at most.
                    complained.drain(..complained.len().saturating_sub(4 * TOLD_CHARACTERS));
                }
            }
        }
        if held.is_wanted() {
            let ended = docker.ask_within(&DockerCall::wait(&id), ENDS_WITHIN).ok();
            let exit_code = ended.filter(|said| said.status == 200).and_then(|said| exit_code(&said.body));
            let said = String::from_utf8_lossy(&complained);
            let skipped = said.chars().count().saturating_sub(TOLD_CHARACTERS);
            let ended = Ended { exit_code, stderr_tail: said.chars().skip(skipped).collect() };
            if let Ok(ended) = serde_json::to_vec(&ended) {
                pipe.send(&[&[HOST_LINE], &*ended, b"\n"].concat());
            }
        }
        // Ends the wait of the other direction, too.
        pipe.close();
    });
}
