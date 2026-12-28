//! A connector that is a container image: what Docker is asked for it, what the answers mean, and what of it may
//! be taken away again (design `connector-local-reach` §4.4).
//!
//! Its container holds the image, its words and its variables and nothing of this computer: no folder, no port,
//! no right. It is alone on a network that leads nowhere. Where the connectors of this app leave through its
//! proxy, a second container on that network hands on to the proxy, under a credential of this one start.
//!
//! Everything that is made is labelled with the start it belongs to and with the process that owns it, and is
//! found again by that alone.

use std::collections::BTreeMap;
use std::fmt;

use codepuppy_contracts::primitives::Redacted;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::decoder::pinned_image;

/// The application Docker comes as.
pub const DOCKER_APP: &str = "com.docker.docker";
/// What it is called where it is installed.
pub const DOCKER_NAME: &str = "Docker";
/// Hands on to the proxy.
const RELAY: &str =
    "docker.io/library/alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2";
/// Where it is reached on the network of the connector.
pub const RELAY_HOST: &str = "codepuppy-relay";
pub const RELAY_PORT: u16 = 3128;
/// This computer, as a container calls it.
const THIS_COMPUTER: &str = "host.docker.internal";

const FETCH: &str = "/images/create";
const OWNER: &str = "codepuppy.connector.owner";
const ATTEMPT: &str = "codepuppy.connector.attempt";
const ROLE: &str = "codepuppy.connector.role";
const IS_CONNECTOR: &str = "connector";
const IS_RELAY: &str = "relay";
/// The connector is told where it leaves by these, whatever its package says of them.
const PROXY_VARIABLES: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"];

/// An image by what it holds, which no tag of its registry changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedImage {
    /// With its registry.
    pub repository: String,
    /// `sha256:…`.
    pub digest: String,
}

impl PinnedImage {
    /// `None` for a reference that names no content.
    pub fn parse(reference: &str) -> Option<Self> {
        let (registry, path, digest) = pinned_image(reference)?;
        // An image without an owner is one of Docker's own.
        let own = if registry == "docker.io" && !path.contains('/') { "library/" } else { "" };
        Some(Self { repository: format!("{registry}/{own}{path}"), digest: digest.to_owned() })
    }

    fn name(&self) -> String {
        format!("{}@{}", self.repository, self.digest)
    }

    pub fn is_here(&self) -> DockerCall {
        DockerCall::get(format!("/images/{}/json", in_path(&self.name())))
    }

    /// The answer goes on for as long as the image is on its way, one JSON value a line.
    pub fn fetch(&self) -> DockerCall {
        let (from, tag) = (in_path(&self.repository), in_path(&self.digest));
        DockerCall::post(format!("{FETCH}?fromImage={from}&tag={tag}"), None)
    }

    /// What the last answer to [`Self::fetch`] says went wrong. Docker says that it begins before it knows.
    pub fn why_not_fetched(&self, status: u16, body: &[u8]) -> Option<String> {
        let text = String::from_utf8_lossy(body);
        let said = text.lines().find_map(|line| {
            let line: Value = serde_json::from_str(line).ok()?;
            let said = line.pointer("/errorDetail/message").or_else(|| line.get("error"))?;
            Some(said.as_str().map_or_else(|| said.to_string(), str::to_owned))
        });
        let failed = said.or_else(|| (status != 200).then(|| refused(status, body)))?;
        Some(format!("{}: {failed}", self.repository))
    }
}

/// The image that hands on to the proxy.
pub fn relay_image() -> Option<PinnedImage> {
    PinnedImage::parse(RELAY)
}

/// One request to the Docker Engine, below the version of its interface.
#[derive(Clone, PartialEq)]
pub struct DockerCall {
    pub method: &'static str,
    pub path: String,
    pub body: Option<Value>,
}

impl fmt::Debug for DockerCall {
    /// Not what is sent: the variables of a connector are in it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.method, self.path)
    }
}

impl DockerCall {
    fn get(path: String) -> Self {
        Self { method: "GET", path, body: None }
    }

    fn post(path: String, body: Option<Value>) -> Self {
        Self { method: "POST", path, body }
    }

    fn delete(path: String) -> Self {
        Self { method: "DELETE", path, body: None }
    }

    /// Whether Docker is there: it answers `OK`.
    pub fn ping() -> Self {
        Self::get("/_ping".to_owned())
    }

    pub fn start(container: &str) -> Self {
        Self::post(format!("/containers/{}/start", in_path(container)), None)
    }

    /// Answered once it has ended ([`exit_code`]).
    pub fn wait(container: &str) -> Self {
        Self::post(format!("/containers/{}/wait", in_path(container)), None)
    }

    /// Everything it writes and is told from then on, on the same connection.
    pub fn attach(container: &str) -> Self {
        Self::post(format!("/containers/{}/attach?stream=1&stdin=1&stdout=1&stderr=1", in_path(container)), None)
    }

    /// Whether it fetches an image, which takes as long as the image does.
    pub fn is_fetch(&self) -> bool {
        self.path.starts_with(FETCH)
    }

    fn remove(made: &Made) -> Self {
        let id = in_path(&made.id);
        Self::delete(if made.is_network { format!("/networks/{id}") } else { format!("/containers/{id}?force=1&v=1") })
    }
}

/// `text` as one part of a path or of a query.
fn in_path(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte);
    let escaped = |byte: u8| if plain(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") };
    text.bytes().map(escaped).collect()
}

#[derive(Deserialize)]
struct Said {
    message: String,
}

/// What Docker says of a request it did not carry out.
pub fn refused(status: u16, body: &[u8]) -> String {
    let said = serde_json::from_slice::<Said>(body).map(|said| said.message);
    let text: String = said.unwrap_or_else(|_| String::from_utf8_lossy(body).into_owned()).chars().take(300).collect();
    format!("{status} {}", text.trim())
}

/// The id of what was made.
pub fn made_id(body: &[u8]) -> Option<String> {
    let made: Value = serde_json::from_slice(body).ok()?;
    made.get("Id")?.as_str().filter(|id| !id.is_empty()).map(str::to_owned)
}

pub fn exit_code(body: &[u8]) -> Option<i64> {
    serde_json::from_slice::<Value>(body).ok()?.get("StatusCode")?.as_i64()
}

/// What the operating system knows of whether a [`ContainerOwner`] still runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerPresence {
    /// That process still runs.
    Running,
    /// Confirmed ended: no live process runs under its id, or a process born at another time has it now.
    Ended,
    /// Could not be asked; ends and removes nothing.
    Unknown,
}

/// The process that owns containers. With when it was born it is told from a later one of the same number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContainerOwner {
    pub process: u32,
    pub born: u64,
}

impl ContainerOwner {
    fn label(self) -> String {
        format!("{}.{}", self.process, self.born)
    }

    fn parse(label: &str) -> Option<Self> {
        let (process, born) = label.split_once('.')?;
        let (process, born): (u32, u64) = (process.parse().ok()?, born.parse().ok()?);
        (process > 0 && born > 0).then_some(Self { process, born })
    }

    /// Whether what is labelled `label` belongs to a known owner that has certainly ended.
    fn is_gone(label: Option<&str>, presence: &dyn Fn(Self) -> OwnerPresence) -> bool {
        label.and_then(Self::parse).is_some_and(|owner| presence(owner) == OwnerPresence::Ended)
    }
}

/// What the container of a connector is started with, beside its image.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ContainerWords {
    pub args: Vec<String>,
    pub environment: BTreeMap<String, String>,
}

/// One start of a connector in a container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerRun {
    /// Names what is made for it, and nothing else on this computer.
    pub attempt: String,
    pub owner: ContainerOwner,
}

impl ContainerRun {
    fn network(&self) -> String {
        format!("codepuppy-{}", self.attempt)
    }

    fn labels(&self, role: &str) -> Value {
        json!({ OWNER: self.owner.label(), ATTEMPT: self.attempt, ROLE: role })
    }

    /// A network that leads nowhere.
    pub fn make_network(&self) -> DockerCall {
        let network = json!({ "Name": self.network(), "Internal": true, "Labels": self.labels(IS_CONNECTOR) });
        DockerCall::post("/networks/create".to_owned(), Some(network))
    }

    /// What hands on to the proxy of this app on `port` of this computer.
    pub fn make_relay(&self, image: &PinnedImage, port: u16) -> DockerCall {
        let hands_on = ["nc", "-lk", "-p", &RELAY_PORT.to_string(), "-e", "nc", THIS_COMPUTER, &port.to_string()];
        let relay = json!({
            "Image": image.name(), "Cmd": hands_on, "Labels": self.labels(IS_RELAY),
            "HostConfig": { "Init": true, "NetworkMode": "bridge" },
        });
        DockerCall::post("/containers/create".to_owned(), Some(relay))
    }

    pub fn join(&self, relay: &str) -> DockerCall {
        let joined = json!({ "Container": relay, "EndpointConfig": { "Aliases": [RELAY_HOST] } });
        DockerCall::post(format!("/networks/{}/connect", in_path(&self.network())), Some(joined))
    }

    /// The connector itself. `leaves_by` is the address of the relay with the credential of this start.
    pub fn make_connector(
        &self,
        image: &PinnedImage,
        words: &ContainerWords,
        leaves_by: Option<&Redacted<String>>,
    ) -> DockerCall {
        let own = words.environment.iter().filter(|(name, _)| !PROXY_VARIABLES.contains(&name.as_str()));
        let own = own.map(|(name, value)| format!("{name}={value}"));
        let proxied = leaves_by
            .into_iter()
            .flat_map(|relay| PROXY_VARIABLES.iter().map(move |name| format!("{name}={}", relay.expose_secret())));
        let variables: Vec<_> = own.chain(proxied).collect();
        let mut connector = json!({
            "Image": image.name(), "Env": variables, "Labels": self.labels(IS_CONNECTOR),
            "AttachStdin": true, "AttachStdout": true, "AttachStderr": true, "OpenStdin": true, "StdinOnce": true,
            "Tty": false,
            "HostConfig": { "Init": true, "NetworkMode": self.network(), "AutoRemove": false },
        });
        // Without words of its own the image runs what it is made to run.
        if !words.args.is_empty() {
            connector["Cmd"] = json!(words.args);
        }
        DockerCall::post("/containers/create".to_owned(), Some(connector))
    }

    /// What of this start is there.
    pub fn whats_left(&self) -> [DockerCall; 2] {
        labelled(&format!("{ATTEMPT}={}", self.attempt))
    }
}

impl ContainerOwner {
    /// What of this process is there.
    pub fn whats_left(self) -> [DockerCall; 2] {
        labelled(&format!("{OWNER}={}", self.label()))
    }

    /// What of any process of this app is there.
    pub fn whats_left_of_all() -> [DockerCall; 2] {
        labelled(OWNER)
    }
}

/// Asks for the containers, then for the networks, that are labelled `label`.
fn labelled(label: &str) -> [DockerCall; 2] {
    let with = in_path(&json!({ "label": [label] }).to_string());
    [format!("/containers/json?all=1&filters={with}"), format!("/networks?filters={with}")].map(DockerCall::get)
}

/// A container or a network that was made for a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    id: String,
    is_network: bool,
    is_relay: bool,
    owner: Option<String>,
}

/// What the answers to the two questions of [`ContainerRun::whats_left`] and its like list; `None` when one of
/// them is no list.
pub fn made(containers: &[u8], networks: &[u8]) -> Option<Vec<Made>> {
    #[derive(Deserialize)]
    struct Listed {
        #[serde(rename = "Id")]
        id: String,
        #[serde(rename = "Labels", default)]
        labels: Option<BTreeMap<String, String>>,
    }
    let mut all = Vec::new();
    for (listed, is_network) in [(containers, false), (networks, true)] {
        for Listed { id, labels } in serde_json::from_slice::<Vec<Listed>>(listed).ok()? {
            let label = |name| labels.as_ref().and_then(|labels| labels.get(name)).cloned();
            let is_relay = label(ROLE).as_deref() == Some(IS_RELAY);
            all.push(Made { id, is_network, is_relay, owner: label(OWNER) });
        }
    }
    Some(all)
}

/// Takes all of `made` away: a connector before what it leaves by, and a network once nobody is on it.
pub fn remove(mut made: Vec<Made>) -> Vec<DockerCall> {
    made.sort_by_key(|made| (made.is_network, made.is_relay));
    made.iter().map(DockerCall::remove).collect()
}

/// Those of `made` whose known owner process has certainly ended.
pub fn left_behind(made: Vec<Made>, presence: &dyn Fn(ContainerOwner) -> OwnerPresence) -> Vec<Made> {
    made.into_iter().filter(|made| ContainerOwner::is_gone(made.owner.as_deref(), presence)).collect()
}

/// How it is with Docker on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockerState {
    Answers,
    /// It is here, and does not answer.
    Stopped,
    /// It does not answer, and nobody could say whether it is here.
    Unclear,
    Missing,
}

impl DockerState {
    /// `answers` where it listens, `has_place` when something is at a place it listens at, `is_installed` when its
    /// application is here, `None` when that could not be read.
    pub fn of(answers: bool, has_place: bool, is_installed: impl FnOnce() -> Option<bool>) -> Self {
        if answers {
            return Self::Answers;
        }
        match has_place.then_some(true).or_else(is_installed) {
            Some(true) => Self::Stopped,
            Some(false) => Self::Missing,
            None => Self::Unclear,
        }
    }
}

/// Whether Docker may be opened for a start. The first one that needs it opens it (`connector-local-reach` C-2). What
/// the user closed after it `has_answered` stays closed for what the engine starts by itself: only a use of the
/// connector or a test opens it again, which `is_asked_for` says. Nor does the engine by itself open one that is
/// not known to be here.
pub const fn may_open(state: DockerState, is_asked_for: bool, has_answered: bool) -> bool {
    is_asked_for || (matches!(state, DockerState::Stopped) && !has_answered)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const DIGEST: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn image(name: &str) -> PinnedImage {
        PinnedImage::parse(&format!("{name}@{DIGEST}")).unwrap()
    }

    fn run() -> ContainerRun {
        ContainerRun { attempt: "one".to_owned(), owner: ContainerOwner { process: 42, born: 7 } }
    }

    #[test]
    fn an_image_is_asked_for_by_what_it_holds_and_never_by_a_tag() {
        for (written, repository) in [
            ("notes", "docker.io/library/notes"),
            ("notes:1.2", "docker.io/library/notes"),
            ("someone/notes:1.2", "docker.io/someone/notes"),
            ("ghcr.io/someone/notes", "ghcr.io/someone/notes"),
            ("localhost:5000/notes:1.2", "localhost:5000/notes"),
        ] {
            assert_eq!(image(written).repository, repository, "{written}");
        }
        assert_eq!(PinnedImage::parse("someone/notes:1.2"), None);
        assert_eq!(PinnedImage::parse("someone/notes@sha256:short"), None);
        assert!(relay_image().is_some());
        let notes = image("someone/notes:1.2");
        let hex = DIGEST.trim_start_matches("sha256:");
        assert_eq!(notes.is_here().path, format!("/images/docker.io%2Fsomeone%2Fnotes%40sha256%3A{hex}/json"));
        let fetched = format!("/images/create?fromImage=docker.io%2Fsomeone%2Fnotes&tag=sha256%3A{hex}");
        assert_eq!(notes.fetch().path, fetched);
    }

    /// Docker answers 200 and says only later, in the body, that it could not.
    #[test]
    fn an_image_that_did_not_come_says_why_also_where_the_answer_began_well() {
        let notes = image("someone/notes");
        let going = b"{\"status\":\"Pulling\"}\n{\"status\":\"Download complete\"}\n";
        assert_eq!(notes.why_not_fetched(200, going), None);
        let broke =
            b"{\"status\":\"Pulling\"}\n{\"errorDetail\":{\"message\":\"no route to host\"},\"error\":\"no\"}\n";
        assert_eq!(notes.why_not_fetched(200, broke), Some("docker.io/someone/notes: no route to host".to_owned()));
        let refused = notes.why_not_fetched(404, b"{\"message\":\"pull access denied\"}");
        assert_eq!(refused, Some("docker.io/someone/notes: 404 pull access denied".to_owned()));
    }

    #[test]
    fn a_container_has_its_own_words_and_variables_and_nothing_of_this_computer() {
        let words = ContainerWords {
            args: vec!["--stdio".to_owned()],
            environment: [("KEY", "FAKE-key"), ("HTTPS_PROXY", "http://elsewhere")]
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .into(),
        };
        let leaves_by = Redacted::new("http://cp:FAKE-token@codepuppy-relay:3128".to_owned());
        let call = run().make_connector(&image("someone/notes"), &words, Some(&leaves_by));
        assert!(!format!("{call:?}").contains("FAKE-"), "{call:?}");
        let labels = json!({
            "codepuppy.connector.owner": "42.7", "codepuppy.connector.attempt": "one",
            "codepuppy.connector.role": "connector",
        });
        let proxy = leaves_by.expose_secret();
        let environment = [
            "KEY=FAKE-key".to_owned(),
            format!("HTTP_PROXY={proxy}"),
            format!("HTTPS_PROXY={proxy}"),
            format!("http_proxy={proxy}"),
            format!("https_proxy={proxy}"),
        ];
        let whole = json!({
            "Image": format!("docker.io/someone/notes@{DIGEST}"), "Cmd": ["--stdio"], "Env": environment,
            "Labels": labels, "AttachStdin": true, "AttachStdout": true, "AttachStderr": true, "OpenStdin": true,
            "StdinOnce": true, "Tty": false,
            "HostConfig": { "Init": true, "NetworkMode": "codepuppy-one", "AutoRemove": false },
        });
        assert_eq!(call.body, Some(whole));
        // What the image runs by itself, and no way out where there is none.
        let bare = run().make_connector(&image("someone/notes"), &ContainerWords::default(), None).body.unwrap();
        assert_eq!((bare.get("Cmd"), &bare["Env"]), (None, &json!([])));

        let network = run().make_network().body.unwrap();
        assert_eq!((&network["Name"], &network["Internal"]), (&json!("codepuppy-one"), &json!(true)));
        let relay = run().make_relay(&image("alpine"), 4321).body.unwrap();
        let hands_on = json!(["nc", "-lk", "-p", "3128", "-e", "nc", "host.docker.internal", "4321"]);
        assert_eq!((&relay["Cmd"], &relay["Labels"][ROLE]), (&hands_on, &json!("relay")));
        let joined = run().join("relay-id");
        assert_eq!(joined.path, "/networks/codepuppy-one/connect");
        assert_eq!(joined.body.unwrap()["EndpointConfig"]["Aliases"], json!([RELAY_HOST]));
    }

    #[test]
    fn everything_of_a_start_goes_in_order_and_of_other_processes_only_what_is_nobodys() {
        let of = |id: &str, role: &str, owner: Option<&str>| {
            let labels = owner.map(|owner| json!({ OWNER: owner, ROLE: role }));
            json!({ "Id": id, "Labels": labels })
        };
        let containers = json!([
            of("relay", "relay", Some("42.7")),
            of("connector", "connector", Some("42.7")),
            of("later", "connector", Some("42.8")),
            of("gone", "connector", Some("43.7")),
            of("unreadable", "connector", Some("44.7")),
            of("zero", "connector", Some("42.0")),
            of("torn", "connector", Some("nobody")),
        ]);
        let networks = json!([of("network", "connector", Some("42.7")), of("nameless", "", None)]);
        let all = made(containers.to_string().as_bytes(), networks.to_string().as_bytes()).unwrap();
        let paths = |made| remove(made).into_iter().map(|call| call.path).collect::<Vec<_>>();
        let of_the_start: Vec<_> = all.iter().filter(|made| made.owner.as_deref() == Some("42.7")).cloned().collect();
        assert_eq!(
            paths(of_the_start),
            ["/containers/connector?force=1&v=1", "/containers/relay?force=1&v=1", "/networks/network"]
        );
        let left = left_behind(all, &|owner| match owner.process {
            42 if owner.born == 7 => OwnerPresence::Running,
            42 | 43 => OwnerPresence::Ended,
            _ => OwnerPresence::Unknown,
        });
        let left: Vec<_> = left.iter().map(|made| made.id.as_str()).collect();
        assert_eq!(left, ["later", "gone"]);
        assert_eq!(made(b"{}", b"[]"), None);
        let [containers, networks] = run().whats_left();
        let with = "%7B%22label%22%3A%5B%22codepuppy.connector.attempt%3Done%22%5D%7D";
        assert_eq!(containers.path, format!("/containers/json?all=1&filters={with}"));
        assert_eq!(networks.path, format!("/networks?filters={with}"));
    }

    #[test]
    fn docker_that_does_not_answer_is_told_from_docker_that_is_not_here() {
        assert_eq!(DockerState::of(true, true, || panic!("it answers")), DockerState::Answers);
        assert_eq!(DockerState::of(false, true, || panic!("it has been here")), DockerState::Stopped);
        assert_eq!(DockerState::of(false, false, || Some(true)), DockerState::Stopped);
        assert_eq!(DockerState::of(false, false, || None), DockerState::Unclear);
        assert_eq!(DockerState::of(false, false, || Some(false)), DockerState::Missing);
    }
}
