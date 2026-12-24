//! The script a network hands out to say which proxy leads to which address (PAC). macOS runs it, apart from
//! this process and with nothing of this computer in its reach; what it returned is read here, because macOS
//! itself knows fewer words of it than the desktop's browser engine did.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use super::http::{config_value, system_curl};
use super::user_proxy::{Route, routes_of_script};
use crate::subprocess::{ToolRun, run};

const SCRIPT_TOOL: &str = "/usr/bin/osascript";
/// Runs the script it reads for one address and prints the name of the proxy it returned.
const ASK_SCRIPT: &str = "ObjC.import('Foundation');
ObjC.bindFunction('CFNetworkCopyProxiesForAutoConfigurationScript', ['id', ['id', 'id', 'void *']]);
function run() {
  const read = $.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile;
  const asked = JSON.parse($.NSString.alloc.initWithDataEncoding(read, $.NSUTF8StringEncoding).js);
  const url = $.NSURL.URLWithString($(asked.url));
  const found = $.CFNetworkCopyProxiesForAutoConfigurationScript($(asked.script), url, null);
  const first = (ObjC.deepUnwrap(found) || [])[0] || {};
  return first.kCFProxyHostNameKey || '';
}";
/// Makes the script return all it says as the name of one proxy, which macOS passes on as it is. A script that
/// fails for an address says nothing against going there directly.
const SAY_ALL: &str = "
;var codepuppySays = FindProxyForURL;
FindProxyForURL = function (url, host) {
  var said, name = 'x';
  try { said = String(codepuppySays(url, host)); } catch (failed) { said = 'DIRECT'; }
  for (var at = 0; at < said.length && at < 2048; at++) name += ('000' + said.charCodeAt(at).toString(16)).slice(-4);
  return 'PROXY ' + name + ':1';
};";
const SCRIPT_CAP: usize = 1024 * 1024;
const ANSWER_CAP: usize = 64 * 1024;
/// How long the server of a script may take.
const FETCHED_WITHIN: Duration = Duration::from_secs(4);
/// How long a script counts before it is fetched anew, and as long the lack of one.
const KEPT: Duration = Duration::from_secs(30);

struct Fetched {
    from: Vec<String>,
    at: Instant,
    script: Option<String>,
    /// What it said, by the address.
    said: BTreeMap<String, Vec<Route>>,
}

/// The scripts of the network, as they were fetched last.
#[derive(Clone, Default)]
pub(super) struct ProxyScripts(Arc<Mutex<Option<Fetched>>>);

impl ProxyScripts {
    /// What the first script of `urls` that can be had says about `address`; `None` when there is none, or it is
    /// no script. `within` is for the script to run. Only the first who asks waits for its server.
    pub(super) fn ask(&self, urls: &[String], address: &str, within: Duration) -> Option<Vec<Route>> {
        let script = {
            // Held while it is fetched: the others that ask meanwhile want the same one.
            let mut kept = self.kept();
            let fetched = match kept.as_mut().filter(|fetched| fetched.from == urls) {
                Some(fetched) => {
                    if fetched.at.elapsed() >= KEPT {
                        fetched.at = Instant::now();
                        self.fetch_anew(urls);
                    }
                    fetched
                }
                None => kept.insert(Fetched::of(urls)),
            };
            if let Some(said) = fetched.said.get(address) {
                return Some(said.clone());
            }
            fetched.script.clone()?
        };
        let said = routes_of_script(&run_script(&script, address, within)?);
        if let Some(fetched) = self.kept().as_mut().filter(|fetched| fetched.script.as_ref() == Some(&script)) {
            fetched.said.insert(address.to_owned(), said.clone());
        }
        Some(said)
    }

    fn kept(&self) -> MutexGuard<'_, Option<Fetched>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fetches the script of `urls` again on a thread of its own. The one there is counts until then.
    fn fetch_anew(&self, urls: &[String]) {
        let (scripts, urls) = (self.clone(), urls.to_vec());
        let fetch = move || {
            let fetched = Fetched::of(&urls);
            if let Some(old) = scripts.kept().as_mut().filter(|old| old.from == urls) {
                *old = fetched;
            }
        };
        // Without a thread the next one tries.
        thread::Builder::new().name("proxy-script".into()).spawn(fetch).ok();
    }
}

impl Fetched {
    fn of(urls: &[String]) -> Self {
        let script = urls.iter().find_map(|url| fetch(url));
        Self { from: urls.to_vec(), at: Instant::now(), script, said: BTreeMap::new() }
    }
}

/// The script at `url`, which is reached without a proxy. Curl reads the address, in which there may be a login:
/// what a program is started with is for everybody to see.
fn fetch(url: &str) -> Option<String> {
    let seconds = FETCHED_WITHIN.as_secs().to_string();
    let options = ["--disable", "--silent", "--fail", "--location", "--proto", "=http,https", "--noproxy", "*"];
    let options = options.into_iter().chain(["--max-time", &seconds, "--config", "-"]);
    let output = run(ToolRun {
        program: &system_curl(),
        args: options.map(Into::into).collect(),
        stdin: format!("url = {}\n", config_value(url)?).into_bytes(),
        timeout: FETCHED_WITHIN + Duration::from_secs(1),
        stdout_cap: SCRIPT_CAP,
    });
    let output = output.ok().filter(|output| output.status.success() && !output.truncated)?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// What `script` says about `address`, in its own words.
fn run_script(script: &str, address: &str, within: Duration) -> Option<String> {
    let asked = json!({ "script": format!("{script}{SAY_ALL}"), "url": address });
    let output = run(ToolRun {
        program: Path::new(SCRIPT_TOOL),
        args: ["-l", "JavaScript", "-e", ASK_SCRIPT].map(Into::into).to_vec(),
        stdin: asked.to_string().into_bytes(),
        timeout: within,
        stdout_cap: ANSWER_CAP,
    });
    let output = output.ok().filter(|output| output.status.success() && !output.truncated)?;
    let units = output.stdout.strip_prefix(b"x")?.trim_ascii_end().chunks(4);
    let units = units.map(|unit| u16::from_str_radix(std::str::from_utf8(unit).ok()?, 16).ok());
    String::from_utf16(&units.collect::<Option<Vec<_>>>()?).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::network::test_server::{Reply, TestServer};

    /// The address of a script may hold a name and a password, and every program sees how another was started.
    #[test]
    fn nobody_sees_the_address_a_script_is_fetched_from() {
        let server = TestServer::start(vec![Reply::Hang]);
        let url = format!("http://me:pac-secret-7261@127.0.0.1:{}/a\"b.pac", server.port);
        let fetching = thread::spawn(move || fetch(&url));
        let asked = server.next_request();
        assert!(asked.request_line().starts_with("GET /a"), "{}", asked.request_line());
        assert_eq!(asked.header("Authorization").as_deref(), Some("Basic bWU6cGFjLXNlY3JldC03MjYx"));
        let running = std::process::Command::new("/bin/ps").args(["-Awwo", "args="]).output().unwrap();
        let running = String::from_utf8_lossy(&running.stdout).into_owned();
        assert!(running.lines().any(|line| line.contains("curl")), "it is being fetched");
        assert!(!running.contains("pac-secret-7261"), "it stands in the arguments of a program");
        drop(server);
        fetching.join().unwrap();
    }

    #[test]
    fn a_script_counts_until_its_server_has_given_a_newer_one() {
        let within = Duration::from_secs(10);
        let direct = Reply::Status(200, "function FindProxyForURL() { return 'DIRECT' }");
        let server = TestServer::start(vec![direct, Reply::Hang]);
        let (scripts, urls) = (ProxyScripts::default(), [server.base()]);
        let ask = || scripts.ask(&urls, "https://api.example.com/", within);
        assert_eq!(ask().unwrap(), [Route::Direct]);
        assert!(server.next_request().request_line().starts_with("GET / "));
        scripts.kept().as_mut().unwrap().at = Instant::now().checked_sub(KEPT).unwrap();
        let began = Instant::now();
        assert_eq!(ask().unwrap(), [Route::Direct]);
        assert!(began.elapsed() < Duration::from_secs(2), "nobody waits for a server that hangs now");
        assert!(server.next_request().request_line().starts_with("GET / "), "it is asked again beside that");
    }
}
