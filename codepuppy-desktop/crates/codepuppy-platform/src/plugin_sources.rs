//! What an extension from outside is read by ([`SourcePorts`]): the network, git and the folders of this computer.
//! Everything is only read. What git needs a place for is in a folder of its own that is gone with the answer.

use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use codepuppy_account::GITHUB_RELAY_HOST;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_extensions::conversion::plugin::{Node, Tree};
use codepuppy_extensions::sources::search::{Lists, Search, TIME};
use codepuppy_extensions::sources::{
    Answer, FetchFault, LARGEST_DOWNLOAD, LARGEST_FOLDER, Question, SourcePorts, Waiter,
};
use serde_json::Value;

use crate::clock::SystemClock;
use crate::crypto::{OsSecretSource, SecretSource, encode_hex};
use crate::ed25519::sha512;
use crate::fence::SANDBOX_EXEC;
use crate::filesystem::installed_git;
use crate::hardening::restrict_directory_to_owner;
use crate::network::{HttpExchangePort, HttpRequest, HttpUrl, HttpVerb, TransportFailure, user_proxy};
use crate::process::ProcessSpec;
use crate::programs::locate_program;
use crate::proxy::{EgressDialer, NarrowProxy, UserProxyDialer, parse_authority};
use crate::pty::{PtyError, SessionTerms};
use crate::subprocess::printed_or_complained;
use crate::user_variable;

/// How long another service may take to hand out a repository.
const CLONE: Duration = Duration::from_secs(60);
/// Files and folders of one source. Somebody who chooses all of a disk hears it soon.
const MOST_ENTRIES: usize = 100_000;
/// More than the name of a folder takes.
const PRINTED: usize = 1024 * 1024;
/// Prints a folder as one file: all of it below one name, and without what only this system keeps of a file.
const PACK: [&str; 12] = [
    "/usr/bin/tar",
    "-c",
    "-f",
    "-",
    "--no-mac-metadata",
    "--no-xattrs",
    "--no-acls",
    "--no-fflags",
    "--exclude",
    KEPT_BY_GIT,
    "-s",
    "|^\\.|plugin|S",
];
/// What version control keeps of a folder beside what is in it.
const KEPT_BY_GIT: &str = ".git";

/// The terms on which a program of somebody else runs beside a folder of its own.
pub type OutsideTerms = dyn Fn(&Path) -> Result<SessionTerms, PtyError> + Send + Sync;

/// [`SourcePorts`] over the network and the disk of this computer.
#[derive(Clone)]
pub struct SystemSources {
    http: Arc<dyn HttpExchangePort>,
    read_jsonc: fn(&[u8]) -> Option<Value>,
    terms: Option<Arc<OutsideTerms>>,
    clock: SystemClock,
    lists: Lists,
    /// Who connects to a server whose address came of a source.
    dialer: Arc<dyn EgressDialer>,
    /// Whether whoever asks still waits for any of it.
    goes_on: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl SystemSources {
    /// `terms` are for the commands of a marketplace; without them none is run. `lists` are those of the official
    /// marketplaces that were read before.
    pub fn new(
        http: Arc<dyn HttpExchangePort>,
        read_jsonc: fn(&[u8]) -> Option<Value>,
        terms: Option<Arc<OutsideTerms>>,
        lists: Lists,
    ) -> Self {
        let (clock, dialer) = (SystemClock::new(), Arc::new(UserProxyDialer::default()));
        Self { http, read_jsonc, terms, clock, lists, dialer, goes_on: Arc::new(|| true) }
    }

    /// The same for somebody who waits only for as long as it `goes_on`.
    #[must_use]
    pub fn as_long_as(self, goes_on: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self { goes_on: Arc::new(goes_on), ..self }
    }

    /// Looks for `words` in all of them at once, while this thread does what is to be done `beside`. Comes back when every
    /// one has said what it has, or that it does not say it.
    pub fn search(&self, words: &str, beside: impl FnOnce()) -> Search {
        let (mut search, mut due) = Search::at_once(words);
        let mut beside = Some(beside);
        thread::scope(|scope| {
            let (tell, told) = mpsc::channel();
            while search.is_asking() {
                for query in due.drain(..) {
                    let (tells, asked) = (tell.clone(), query.clone());
                    let ask = move || tells.send(asked.answer(self)).ok();
                    if thread::Builder::new().spawn_scoped(scope, ask).is_err() {
                        tell.send(query.lost()).ok();
                    }
                }
                beside.take().into_iter().for_each(|beside| beside());
                // None of them takes longer than its source may.
                let Ok(answered) = told.recv_timeout(TIME + CLONE) else { break };
                // Whoever is told of it here knows the search by its own name.
                due = search.take_in(answered, self.clock.now_utc(), &|_| String::new());
            }
        });
        search
    }
}

const fn fault(failure: TransportFailure) -> FetchFault {
    match failure {
        TransportFailure::ResponseTooLarge => FetchFault::TooLarge,
        TransportFailure::Timeout => FetchFault::Slow,
        _ => FetchFault::Network,
    }
}

impl SourcePorts for SystemSources {
    fn fetch(&self, url: &str, time: Duration, waiter: &Waiter) -> Result<Vec<u8>, FetchFault> {
        let url = HttpUrl::parse(url).map_err(|_| FetchFault::Network)?;
        let is_ours = url.host() == GITHUB_RELAY_HOST;
        let request = HttpRequest::new(HttpVerb::Get, url, time).keeping(LARGEST_DOWNLOAD);
        let request = if is_ours { request } else { request.to_others() };
        let (waiter, goes_on) = (waiter.clone(), Arc::clone(&self.goes_on));
        let request = request.while_waited_for(move || goes_on() && !waiter.is_gone());
        let answer = self.http.exchange(&request).map_err(fault)?;
        if (200..300).contains(&answer.status) { Ok(answer.body) } else { Err(FetchFault::Http(answer.status)) }
    }

    fn ask(&self, question: &Question<'_>) -> Result<Answer, FetchFault> {
        let url = HttpUrl::parse(question.url).ok().filter(HttpUrl::is_https).ok_or(FetchFault::Network)?;
        let server = parse_authority(&url.authority()).map_err(|_| FetchFault::Network)?;
        // Whoever wrote the address may have meant something in the network of this computer: the proxy tells.
        let proxy = NarrowProxy::to(vec![server], Arc::clone(&self.dialer)).map_err(|_| FetchFault::Network)?;
        let request = HttpRequest::new(HttpVerb::Get, url, question.time).through(proxy.address());
        let request = request.header("Accept", question.accepts).map_err(|_| FetchFault::Network)?;
        let request = match question.pass {
            Some(pass) => request.bearer(pass.clone()).map_err(|_| FetchFault::Network)?,
            None => request,
        };
        let answer = self.http.exchange(&request).map_err(fault)?;
        Ok(Answer { status: answer.status, headers: answer.headers, body: answer.body })
    }

    fn pause(&self, time: Duration) {
        thread::sleep(time);
    }

    fn relay(&self) -> &str {
        GITHUB_RELAY_HOST
    }

    fn now(&self) -> MonotonicInstant {
        self.clock.monotonic()
    }

    fn lists(&self) -> &Lists {
        &self.lists
    }

    fn clone_repository(&self, url: &str) -> Result<(Tree, String), String> {
        cloned(url, "https")
    }

    fn read_folder(&self, path: &str) -> Result<(String, Tree), String> {
        let folder = fs::canonicalize(path).map_err(|error| error.to_string())?;
        let tree = captured(&folder).map_err(|error| error.to_string())?;
        let path = folder.into_os_string().into_string().map_err(|_| "its name is no text")?;
        Ok((path, tree))
    }

    fn locate(&self, command: &str, time: Duration) -> Result<(String, Vec<u8>), String> {
        let terms = self.terms.as_ref().ok_or("there is no fence to run its command in")?;
        located(command, time, terms.as_ref())
    }

    fn has_program(&self, name: &str) -> bool {
        let home = user_variable("HOME").map(PathBuf::from).unwrap_or_default();
        locate_program(name, &home).is_some()
    }

    fn sha512(&self, content: &[u8]) -> Vec<u8> {
        sha512(&[content]).to_vec()
    }

    fn read_jsonc(&self, content: &[u8]) -> Option<Value> {
        (self.read_jsonc)(content)
    }
}

/// A folder of this app alone, gone with it.
struct OwnFolder(PathBuf);

impl OwnFolder {
    fn create() -> io::Result<Self> {
        let mut nonce = [0_u8; 16];
        OsSecretSource.fill(&mut nonce)?;
        let folder = std::env::temp_dir().join(format!("codepuppy-source-{}", encode_hex(&nonce)));
        fs::create_dir(&folder)?;
        let folder = Self(folder);
        restrict_directory_to_owner(&folder.0)?;
        Ok(folder)
    }
}

impl Drop for OwnFolder {
    fn drop(&mut self) {
        // What is left of it is in the folder the system empties.
        fs::remove_dir_all(&self.0).ok();
    }
}

/// The repository at `url` as it is now, by `scheme` and no other way, with the commit that is. Git gets no setting, no
/// key and no question of the user.
fn cloned(url: &str, scheme: &str) -> Result<(Tree, String), String> {
    let git = installed_git().ok_or("git is not installed")?;
    let place = OwnFolder::create().map_err(|error| error.to_string())?;
    let folder = place.0.join("repository");
    let ask = |arguments: &[&OsStr]| {
        let mut spec = ProcessSpec::new(&git, &place.0)
            .inherit_env(&["PATH", "TMPDIR", "SYSTEMROOT", "TEMP"])
            .env("HOME", &place.0)
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", null_device())
            .env("GIT_CONFIG_SYSTEM", null_device());
        if let Ok(Some(proxy)) = user_proxy() {
            spec = spec.env("HTTPS_PROXY", proxy.url.expose_secret()).env("NO_PROXY", proxy.bypass.join(","));
        }
        let allowed = format!("protocol.{scheme}.allow=always");
        for setting in ["protocol.allow=never", &allowed, "http.followRedirects=false", "credential.helper="] {
            spec = spec.arg("-c").arg(setting);
        }
        let spec = arguments.iter().fold(spec, |spec, argument| spec.arg(argument));
        printed_or_complained(&spec, CLONE, 1024).map_err(|complaint| {
            let complaint = String::from_utf8_lossy(&complaint).replace(&*folder.to_string_lossy(), "");
            let lines = complaint.lines().filter(|line| !line.starts_with("Cloning into"));
            let said = lines.collect::<Vec<_>>().join(" ");
            if said.trim().is_empty() { String::from("git did not finish in time") } else { said }
        })
    };
    let folder_name = folder.as_os_str();
    let clone = ["clone", "--quiet", "--depth", "1", "--single-branch", "--no-tags", "--", url].map(OsStr::new);
    ask(&[&clone[..], &[folder_name]].concat())?;
    let [at, head, name] = ["-C", "rev-parse", "HEAD"].map(OsStr::new);
    let commit = String::from_utf8_lossy(&ask(&[at, folder_name, head, name])?).trim().to_owned();
    let tree = captured(&folder).map_err(|error| error.to_string())?;
    Ok((tree, commit))
}

/// The folder `command` prints, by which a marketplace has a plugin found (`locateCommandSource` of
/// `packages/ui-mac/src/main/plugin-command-source.ts`), and all of it in one archive. The command runs in a fence or not
/// at all, and gets nothing of the user's variables but where the programs are. What it names is read in that fence too:
/// a folder with something in it that the fence keeps from the command comes to nothing.
fn located(command: &str, time: Duration, terms: &OutsideTerms) -> Result<(String, Vec<u8>), String> {
    let place = OwnFolder::create().map_err(|error| error.to_string())?;
    let given = terms(&place.0).map_err(|error| error.to_string())?;
    let fence = given.fence.ok_or("there is no fence to run its command in")?;
    let home = user_variable("HOME").map(PathBuf::from).unwrap_or_else(|| place.0.clone());
    let run = |program: &[&str], most: usize| {
        let spec = ProcessSpec::new(SANDBOX_EXEC, &home).inherit_env(&["PATH", "LANG", "TMPDIR", "HOME"]);
        let spec = given.env.iter().fold(spec, |spec, (name, value)| spec.env(name, value));
        let spec = program.iter().fold(spec.arg("-p").arg(&fence.text), |spec, word| spec.arg(word));
        printed_or_complained(&spec, time, most).map_err(|complaint| {
            let complaint = String::from_utf8_lossy(&complaint).trim().to_owned();
            if complaint.is_empty() { format!("{command}: it failed or did not finish in time") } else { complaint }
        })
    };
    let printed = String::from_utf8_lossy(&run(&["/bin/sh", "-c", command], PRINTED)?).into_owned();
    let folder = printed.strip_suffix('\n').unwrap_or(&printed);
    if folder.contains('\n') || !Path::new(folder).is_absolute() {
        return Err(format!("{command}: it does not print one folder"));
    }
    let packed = run(&[&PACK[..], &["-C", folder, "."]].concat(), LARGEST_FOLDER)?;
    Ok((folder.to_owned(), packed))
}

const fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// What is in `folder` as it is there: a link as a link, wherever it leads, and nothing that is neither file, folder nor
/// link. What git keeps of it (`.git`) is no part of it.
fn captured(folder: &Path) -> io::Result<Tree> {
    let too_large = || io::Error::new(ErrorKind::FileTooLarge, "the folder is too large");
    let (mut tree, mut unread, mut left) = (Tree::new(), vec![String::new()], LARGEST_FOLDER as u64);
    while let Some(inner) = unread.pop() {
        for entry in fs::read_dir(folder.join(&inner))? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| ErrorKind::InvalidFilename)?;
            if name == KEPT_BY_GIT {
                continue;
            }
            let path = if inner.is_empty() { name } else { format!("{inner}/{name}") };
            let found = entry.metadata()?;
            let node = if found.is_symlink() {
                let target = fs::read_link(entry.path())?.into_os_string();
                Node::Link { target: target.into_string().map_err(|_| ErrorKind::InvalidFilename)? }
            } else if found.is_dir() {
                unread.push(path.clone());
                Node::Folder { mode: mode_of(&found) }
            } else if found.is_file() {
                let mut content = Vec::new();
                fs::File::open(entry.path())?.take(left + 1).read_to_end(&mut content)?;
                left = left.checked_sub(content.len() as u64).ok_or_else(too_large)?;
                Node::File { mode: mode_of(&found), content }
            } else {
                continue;
            };
            tree.insert(path, node);
            if tree.len() > MOST_ENTRIES {
                return Err(too_large());
            }
        }
    }
    Ok(tree)
}

/// Who may do what with it, as a package keeps it.
#[cfg(unix)]
fn mode_of(found: &Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    found.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn mode_of(found: &Metadata) -> u32 {
    if found.is_dir() { 0o755 } else { 0o644 }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::Cell;
    use std::net::TcpStream;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::time::Instant;

    use codepuppy_contracts::primitives::Redacted;
    use codepuppy_extensions::sources::search::Outside;
    use codepuppy_extensions::sources::{Found, SourceRefusal};

    use super::*;
    use crate::network::test_server::{Reply, TestServer};
    use crate::network::{HttpResponse, SystemHttpClient};
    use crate::proxy::{DialFailure, DialScope, EgressTarget};

    /// A server that says `status` and writes down what it was asked.
    struct Server(Result<u16, TransportFailure>, Mutex<Vec<String>>);

    impl HttpExchangePort for Server {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
            self.1.lock().unwrap().push(format!("{} {:?}", request.url().as_str(), request.timeout()));
            assert!(!request.has_bearer() && request.headers().is_empty(), "nothing of the user goes along");
            self.0.map(|status| HttpResponse { status, headers: Vec::new(), body: b"content".to_vec() })
        }
    }

    fn sources(answer: Result<u16, TransportFailure>) -> (SystemSources, Arc<Server>) {
        let server = Arc::new(Server(answer, Mutex::default()));
        let read = |content: &[u8]| serde_json::from_slice(content).ok();
        (SystemSources::new(Arc::clone(&server) as Arc<dyn HttpExchangePort>, read, None, Lists::default()), server)
    }

    #[test]
    fn a_source_is_asked_once_and_its_word_is_told_apart_from_silence() {
        let url = "https://registry.npmjs.org/a";
        let time = Duration::from_secs(30);
        for (answer, expected) in [
            (Ok(200), Ok(b"content".to_vec())),
            (Ok(302), Err(FetchFault::Http(302))),
            (Ok(404), Err(FetchFault::Http(404))),
            (Err(TransportFailure::ResponseTooLarge), Err(FetchFault::TooLarge)),
            (Err(TransportFailure::Timeout), Err(FetchFault::Slow)),
            (Err(TransportFailure::Unreachable), Err(FetchFault::Network)),
        ] {
            let (sources, server) = sources(answer);
            assert_eq!(sources.fetch(url, time, &Waiter::default()), expected, "{answer:?}");
            assert_eq!(*server.1.lock().unwrap(), [format!("{url} 30s")]);
        }
        let (sources, server) = sources(Ok(200));
        assert_eq!(sources.fetch("http://example.com/a", time, &Waiter::default()), Err(FetchFault::Network));
        assert!(server.1.lock().unwrap().is_empty(), "only by https");
    }

    /// One after another they would take two minutes, and nobody waits as long.
    #[test]
    fn all_sources_are_looked_through_beside_each_other() {
        /// Answers once four of them are asked at the same time, and nobody who comes alone.
        #[derive(Default)]
        struct Four(Mutex<(usize, usize)>, Condvar);
        impl HttpExchangePort for Four {
            fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
                let mut asked = self.0.lock().unwrap();
                asked.0 += 1;
                asked.1 += 1;
                self.1.notify_all();
                let soon = Duration::from_secs(20);
                let (mut asked, late) = self.1.wait_timeout_while(asked, soon, |asked| asked.1 < 4).unwrap();
                asked.0 -= 1;
                assert!(!late.timed_out(), "only {} of them", asked.1);
                let url = request.url().as_str();
                let body: &[u8] = if url.contains("/npmjs/") {
                    br#"{"objects":[{"package":{"name":"kit","version":"1.0.0"}}],"total":1}"#
                } else if url.contains("/mcp-registry/") {
                    br#"{"servers":[],"metadata":{}}"#
                } else if url.contains("/anthropics/") {
                    br#"{"plugins":[]}"#
                } else {
                    b"no list"
                };
                Ok(HttpResponse { status: 200, headers: Vec::new(), body: body.to_vec() })
            }
        }
        let four = Arc::new(Four::default());
        let sources = SystemSources { http: four.clone(), ..sources(Ok(200)).0 };
        let at_the_same_time = Cell::new(0);
        let found = sources.search("kit", || {
            let asked = four.1.wait_while(four.0.lock().unwrap(), |asked| asked.1 < 4).unwrap();
            at_the_same_time.set(asked.1);
        });
        assert!(!found.is_asking() && at_the_same_time.get() >= 4, "nor does what is done beside it wait for that");
        let told: Vec<_> = found.told().map(|told| (told.from, told.found, told.is_whole())).collect();
        use Outside::{Claude, Codex, Npm, Registry};
        assert_eq!(told, [(Claude, 0, true), (Codex, 0, false), (Npm, 1, true), (Registry, 0, true)]);
        assert_eq!(
            *four.0.lock().unwrap(),
            (0, 5),
            "the list that cannot be read is asked for where it is at home as well"
        );
    }

    /// The application is about to empty its data, and waits for whoever answers an engine.
    #[test]
    fn no_source_is_waited_for_once_it_does_not_go_on() {
        /// Says nothing for as long as somebody waits for it.
        #[derive(Default)]
        struct Silent(Mutex<usize>, Condvar);
        impl HttpExchangePort for Silent {
            fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
                *self.0.lock().unwrap() += 1;
                self.1.notify_all();
                let until = Instant::now() + Duration::from_secs(20);
                while request.is_waited_for() {
                    assert!(Instant::now() < until, "{} is still waited for", request.url().as_str());
                    thread::sleep(Duration::from_millis(1));
                }
                Err(TransportFailure::ConnectionLost)
            }
        }
        let (silent, goes_on) = (Arc::new(Silent::default()), Arc::new(AtomicBool::new(true)));
        let asks = Arc::clone(&goes_on);
        let sources = SystemSources { http: silent.clone(), ..sources(Ok(200)).0 };
        let found = sources.as_long_as(move || asks.load(Ordering::Relaxed)).search("kit", || {
            drop(silent.1.wait_while(silent.0.lock().unwrap(), |asked| *asked < 4).unwrap());
            goes_on.store(false, Ordering::Relaxed);
        });
        assert!(!found.is_asking() && found.told().all(|told| told.failed.is_some()));
    }

    /// Reaches a server of this test in place of the one that is named, and writes down which that was.
    struct Dialer(u16, Mutex<Vec<(String, DialScope)>>);

    impl EgressDialer for Dialer {
        fn dial(&self, target: &EgressTarget, scope: DialScope, _: Duration) -> Result<TcpStream, DialFailure> {
            self.1.lock().unwrap().push((target.authority(), scope));
            TcpStream::connect(("127.0.0.1", self.0)).map_err(|_| DialFailure::Unreachable)
        }
    }

    /// The address of a registry, and that of whoever gives out its passes, stand in what somebody published.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_server_a_source_names_is_reached_only_where_it_is_out_in_public() {
        // It speaks no TLS, so what is asked of it ends there: that somebody came to it is what counts.
        let far = TestServer::start(vec![Reply::Raw(b"not tls".to_vec())]);
        let dialer = Arc::new(Dialer(far.port, Mutex::default()));
        let sources =
            SystemSources { http: Arc::new(SystemHttpClient::default()), dialer: dialer.clone(), ..sources(Ok(200)).0 };
        let pass = Redacted::new(String::from("one"));
        let ask = |url: &str| {
            let question =
                Question { url, accepts: "application/json", pass: Some(&pass), time: Duration::from_secs(20) };
            sources.ask(&question).unwrap_err()
        };
        for inside in [
            "https://127.0.0.1/v2/",
            "https://10.0.0.7/token",
            "https://169.254.169.254/latest",
            "https://[::1]:5000/v2/",
            "https://localhost:5000/v2/",
            "http://registry.example.com/v2/",
        ] {
            assert_eq!(ask(inside), FetchFault::Network, "{inside}");
        }
        assert!(dialer.1.lock().unwrap().is_empty());
        assert_eq!(ask("https://registry.example.com/v2/"), FetchFault::Network);
        assert_eq!(*dialer.1.lock().unwrap(), [(String::from("registry.example.com:443"), DialScope::PublicOnly)]);
    }

    /// What it answers comes as it is: a registry says in its refusal where a pass is had.
    #[test]
    fn a_server_a_source_names_is_told_what_is_wanted_and_shown_the_pass_it_gave() {
        struct Registry;
        impl HttpExchangePort for Registry {
            fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
                assert_eq!(request.headers(), [(String::from("Accept"), String::from("application/json"))]);
                let status = if request.has_bearer() { 200 } else { 401 };
                let headers = vec![(String::from("www-authenticate"), String::from("Bearer"))];
                Ok(HttpResponse { status, headers, body: b"content".to_vec() })
            }
        }
        let sources = SystemSources { http: Arc::new(Registry), ..sources(Ok(200)).0 };
        let pass = Redacted::new(String::from("one"));
        for (pass, status) in [(None, 401), (Some(&pass), 200)] {
            let (url, time) = ("https://registry.example.com/v2/", Duration::from_secs(30));
            let answer = sources.ask(&Question { url, accepts: "application/json", pass, time }).unwrap();
            let headers = vec![(String::from("www-authenticate"), String::from("Bearer"))];
            assert_eq!(answer, Answer { status, headers, body: b"content".to_vec() });
        }
    }

    /// FIPS 180-4, the digest of `abc`.
    #[test]
    fn what_npm_vouches_for_is_told_by_its_digest() {
        let digest = encode_hex(&sources(Ok(200)).0.sha512(b"abc"));
        assert!(
            digest.starts_with("ddaf35a193617abacc417349ae204131") && digest.ends_with("2a9ac94fa54ca49f"),
            "{digest}"
        );
    }

    #[test]
    fn a_folder_is_read_as_it_is_without_what_git_keeps_of_it() {
        let place = OwnFolder::create().unwrap();
        let root = &place.0;
        fs::create_dir_all(root.join("skills/写作")).unwrap();
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::write(root.join(".git/config"), "url = https://me:key@gitlab.com/a/b").unwrap();
        fs::write(root.join("skills/写作/SKILL.md"), "x").unwrap();
        fs::write(root.join("run.sh"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(root.join("skills/写作/SKILL.md"), fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(root.join("skills"), fs::Permissions::from_mode(0o750)).unwrap();
        fs::set_permissions(root.join("skills/写作"), fs::Permissions::from_mode(0o755)).unwrap();
        // One that leads out of it is told as it is: whoever takes the folder refuses it.
        symlink("/etc/hosts", root.join("hosts")).unwrap();
        std::os::unix::net::UnixListener::bind(root.join("s")).unwrap();
        let (sources, _) = sources(Ok(200));
        // The folder it is chosen by may be another name of it.
        let link = OwnFolder::create().unwrap();
        symlink(root, link.0.join("kit")).unwrap();
        let (path, tree) = sources.read_folder(link.0.join("kit").to_str().unwrap()).unwrap();
        assert_eq!(Path::new(&path), fs::canonicalize(root).unwrap());
        let expected = [
            ("hosts", Node::Link { target: String::from("/etc/hosts") }),
            ("run.sh", Node::File { mode: 0o755, content: b"#!/bin/sh\n".to_vec() }),
            ("skills", Node::Folder { mode: 0o750 }),
            ("skills/写作", Node::Folder { mode: 0o755 }),
            ("skills/写作/SKILL.md", Node::File { mode: 0o644, content: b"x".to_vec() }),
        ];
        assert_eq!(tree, expected.map(|(path, node)| (path.to_owned(), node)).into());
        assert!(sources.read_folder(root.join("none").to_str().unwrap()).is_err());
    }

    #[test]
    fn a_repository_is_cloned_as_it_is_now_and_what_kept_git_from_it_is_told() {
        let place = OwnFolder::create().unwrap();
        let from = place.0.join("from");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("SKILL.md"), "x").unwrap();
        let git = |arguments: &[&str]| {
            let mut git = std::process::Command::new(installed_git().unwrap());
            git.current_dir(&from).env("GIT_CONFIG_GLOBAL", "/dev/null").env("HOME", &place.0);
            let names = ["user.name=a", "user.email=a@example.com", "init.defaultBranch=main", "commit.gpgsign=false"];
            for name in names {
                git.args(["-c", name]);
            }
            let ran = git.args(arguments).output().unwrap();
            assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
            String::from_utf8(ran.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "--quiet"]);
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "a"]);
        let url = format!("file://{}", from.display());
        let (tree, commit) = cloned(&url, "file").unwrap();
        assert_eq!(commit, git(&["rev-parse", "HEAD"]));
        assert_eq!(tree.keys().collect::<Vec<_>>(), ["SKILL.md"]);
        // By no other way than the one that is asked for.
        let refused = cloned(&url, "https").unwrap_err();
        assert!(refused.contains("transport 'file' not allowed"), "{refused}");
        let refused = cloned(&format!("file://{}/none", place.0.display()), "file").unwrap_err();
        assert!(refused.contains("does not appear to be a git repository"), "{refused}");
        assert!(!refused.contains("Cloning into"), "{refused}");
    }

    #[test]
    fn the_folder_git_works_in_is_ours_alone_and_gone_afterwards() {
        let place = OwnFolder::create().unwrap();
        let folder = place.0.clone();
        assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        fs::create_dir(folder.join("a")).unwrap();
        drop(place);
        assert!(!folder.exists());
    }

    /// The official list has one plugin found by `xcrun agent plugin path --plugin-format claude`. Whatever such a command
    /// is, it runs in the fence and names one folder, of which nothing comes that the fence keeps from it.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_plugin_is_found_by_the_command_of_its_marketplace_inside_the_fence() {
        let place = OwnFolder::create().unwrap();
        let folder = fs::canonicalize(&place.0).unwrap();
        let [plugin, keys, list] = ["the plugin", "keys", "list"].map(|name| folder.join(name));
        for (file, content) in [
            (plugin.join(".claude-plugin/plugin.json"), r#"{"name":"kit"}"#),
            (plugin.join("skills/示例/SKILL.md"), "---\nname: one\n---\nDo it.\n"),
            (plugin.join(".git/config"), "[core]"),
            (keys.join("kit/token"), "secret"),
        ] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        let rules = format!("(deny file-write* (subpath {plugin:?}))(deny file-read* (subpath {keys:?}))");
        let text = format!("(version 1)(allow default)(deny network*){rules}");
        let given = move |beside: &Path| {
            assert!(beside.is_dir(), "it has a folder of its own");
            let profile_digest = codepuppy_contracts::primitives::Sha256Digest::hash_bytes(b"");
            let fence = Some(crate::CompiledSeatbeltProfile { text: text.clone(), revision: 0, profile_digest });
            Ok(SessionTerms { fence, env: vec![("SAID".into(), "by the terms".into())] })
        };
        let there = plugin.to_string_lossy().into_owned();
        let quick = Duration::from_secs(20);
        let ask = |command: &str| located(command, quick, &given);
        let is_alone = "[ \"$SAID\" = 'by the terms' ] && [ -z \"$CARGO_MANIFEST_DIR\" ]";
        for command in
            [format!("echo '{there}'"), format!("printf %s '{there}'"), format!("{is_alone} && echo '{there}'")]
        {
            assert_eq!(ask(&command).map(|(folder, _)| folder), Ok(there.clone()), "{command}");
        }
        for (command, says) in [
            (format!("echo '{there}'; echo '{there}'"), "it does not print one folder"),
            (String::from("true"), "it does not print one folder"),
            (String::from("echo plugins/xcode"), "it does not print one folder"),
            (String::from("echo no such tool >&2; exit 3"), "no such tool"),
            (String::from("exit 3"), "it failed or did not finish in time"),
            (format!("touch '{there}/mine' && echo '{there}'"), "Operation not permitted"),
            (format!("echo '{}'", keys.display()), "Operation not permitted"),
            (format!("echo '{}'", folder.display()), "Operation not permitted"),
            (format!("echo '{there}/none'"), "could not chdir"),
        ] {
            let said = ask(&command).map(|(folder, _)| folder).unwrap_err();
            assert!(said.contains(says), "{command}: {said}");
        }
        let said = located("sleep 60", Duration::from_millis(200), &given).unwrap_err();
        assert!(said.contains("did not finish in time"), "{said}");
        // Where there is no fence nothing of it runs.
        let open = |_: &Path| Ok(SessionTerms::default());
        assert!(located(&format!("touch '{}/ran'; echo /", folder.display()), quick, &open).is_err());
        assert!(!folder.join("ran").exists());

        // And what comes of it is the plugin.
        fs::create_dir_all(list.join(".claude-plugin")).unwrap();
        let entry = serde_json::json!({ "name": "one", "source": { "source": "command", "command": format!("echo '{there}'") } });
        let entries = serde_json::json!({ "plugins": [entry] }).to_string();
        fs::write(list.join(".claude-plugin/marketplace.json"), entries).unwrap();
        let (mut sources, _) = sources(Ok(200));
        let Ok(Found::Market(market)) = Found::in_folder(&list.to_string_lossy(), &sources) else { panic!("no list") };
        assert!(matches!(market.take(0, &sources), Err(SourceRefusal::Said(_))), "there is no fence");
        sources.terms = Some(Arc::new(given));
        let Ok(Found::Plugin(found)) = market.take(0, &sources) else { panic!("no plugin") };
        let files: Vec<_> = found.made.plugin.files.keys().map(String::as_str).collect();
        assert_eq!(files, [".claude-plugin/plugin.json", "skills/示例/SKILL.md"]);
        assert_eq!(found.made.plugin.definition["entries"][0]["sourceName"], "one");
        assert_eq!(found.made.plugin.definition["source"]["locator"], there.as_str());
        found.made.plugin.accept().unwrap();
    }
}
