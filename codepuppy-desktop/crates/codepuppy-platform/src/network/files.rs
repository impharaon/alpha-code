//! A large file fetched to a place on the disk by the system's `curl`, which asks nobody but the address it is
//! given and the ones that sends it on to. Who fetches it knows its length and checks its bytes.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::http::{HttpUrl, config_value, system_curl};
use super::user_proxy;
use crate::subprocess::{RunError, ToolRun, run_while};

/// An address that says nothing for this long is given up.
const CONNECT: Duration = Duration::from_secs(10);
/// So is one that stops sending.
const IDLE: Duration = Duration::from_secs(30);
/// How often a caller hears how far it is.
const LOOK: Duration = Duration::from_millis(100);
/// Redirects that are followed, each to HTTPS.
const HOPS: u8 = 3;
/// Longer than any fetch takes: those that stand still end by [`IDLE`].
const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);

/// Why a file did not arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FileFetchFailure {
    #[error("the server could not be reached")]
    Unreachable,
    #[error("the server stopped answering")]
    TimedOut,
    #[error("the server answered HTTP {0}")]
    Status(u16),
    /// It is longer than expected.
    #[error("the server sent another file")]
    OtherFile,
    #[error("the connection was refused or broke")]
    Broken,
    #[error("the file cannot be written")]
    Disk,
    /// Nobody waits for it any more.
    #[error("the download was cancelled")]
    Cancelled,
}

/// One file to fetch.
#[derive(Clone, Copy, Debug)]
pub struct FileFetch<'a> {
    pub url: &'a HttpUrl,
    /// Written from its beginning. What is there of an earlier attempt is lost.
    pub into: &'a Path,
    /// Its whole length.
    pub bytes: u64,
}

/// Fetches files. Blocks until the file is there or nobody waits for it; not from the UI thread.
pub trait FileFetchPort: Send + Sync {
    /// Fetches the whole of `file` and gives the host it came from in the end. `goes_on` hears how many bytes are
    /// there, and says whether anybody still waits.
    fn fetch_file(&self, file: FileFetch<'_>, goes_on: &mut dyn FnMut(u64) -> bool)
    -> Result<String, FileFetchFailure>;
}

/// [`FileFetchPort`] over the system's `curl`.
#[derive(Clone, Debug)]
pub struct CurlFileFetcher {
    program: PathBuf,
}

impl Default for CurlFileFetcher {
    fn default() -> Self {
        Self { program: system_curl() }
    }
}

/// How one run of `curl` ended.
enum Ended {
    /// The status, and the address that answered.
    Answered(u16, String),
    /// It sends the file from its beginning only.
    Whole,
    Failed(FileFetchFailure),
}

impl CurlFileFetcher {
    /// Fetches what is behind the first `from` bytes of `file`, which are there already.
    fn attempt(
        &self,
        file: FileFetch<'_>,
        from: u64,
        goes_on: &mut dyn FnMut(u64) -> bool,
    ) -> Result<Ended, FileFetchFailure> {
        let value = |text: &str| config_value(text).ok_or(FileFetchFailure::Disk);
        let scheme = if file.url.is_https() { "=https" } else { "=http" };
        let mut config = format!(
            "url = {}\noutput = {}\nproto = \"{scheme}\"\nproto-redir = \"{scheme}\"\nmax-redirs = {HOPS}\n",
            value(file.url.as_str())?,
            value(file.into.to_str().ok_or(FileFetchFailure::Disk)?)?,
        );
        config.push_str("location\nsilent\nfail\nheader = \"Accept-Encoding: identity\"\n");
        config.push_str(&format!("connect-timeout = {}\n", CONNECT.as_secs()));
        config.push_str(&format!("speed-limit = 1\nspeed-time = {}\n", IDLE.as_secs()));
        config.push_str(&format!("max-filesize = {}\nwrite-out = \"%{{http_code}} %{{url_effective}}\"\n", file.bytes));
        if file.url.is_loopback() {
            config.push_str("noproxy = \"*\"\n");
        } else if let Some(proxy) = user_proxy().map_err(|_| FileFetchFailure::Unreachable)? {
            config.push_str(&format!("proxy = {}\n", value(proxy.url.expose_secret())?));
            config.push_str(&format!("noproxy = {}\n", value(&proxy.bypass.join(","))?));
        }
        if from > 0 {
            config.push_str(&format!("continue-at = {from}\n"));
        }
        let (mut looked, mut waited) = (Instant::now(), true);
        let output = run_while(
            ToolRun {
                program: &self.program,
                // `--disable` must come first: no user `.curlrc` may add options.
                args: vec![OsString::from("--disable"), OsString::from("--config"), OsString::from("-")],
                stdin: config.into_bytes(),
                timeout: LONGEST,
                stdout_cap: 16 * 1024,
            },
            &mut || {
                if looked.elapsed() >= LOOK {
                    looked = Instant::now();
                    waited = goes_on(length(file.into).min(file.bytes));
                }
                waited
            },
        );
        let output = match output {
            Ok(output) => output,
            Err(_) if !waited => return Err(FileFetchFailure::Cancelled),
            Err(RunError::TimedOut) => return Ok(Ended::Failed(FileFetchFailure::TimedOut)),
            Err(RunError::Spawn(_) | RunError::Wait(_)) => return Err(FileFetchFailure::Broken),
        };
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        let (status, address) = said.split_once(' ').unwrap_or_default();
        Ok(match output.status.code() {
            Some(0) => Ended::Answered(status.parse().unwrap_or_default(), address.to_owned()),
            Some(22) => Ended::Failed(FileFetchFailure::Status(status.parse().unwrap_or_default())),
            Some(5..=7) => Ended::Failed(FileFetchFailure::Unreachable),
            Some(28) => Ended::Failed(FileFetchFailure::TimedOut),
            Some(33 | 36) => Ended::Whole,
            Some(63) => Ended::Failed(FileFetchFailure::OtherFile),
            Some(23) => return Err(FileFetchFailure::Disk),
            _ => Ended::Failed(FileFetchFailure::Broken),
        })
    }
}

fn length(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |file| file.len())
}

/// The host of `address`.
fn host(address: &str) -> String {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    rest.split(['/', '?', ':']).next().unwrap_or_default().to_owned()
}

impl FileFetchPort for CurlFileFetcher {
    /// A connection that breaks is taken up again behind what has arrived, as often as that brings more of it.
    fn fetch_file(
        &self,
        file: FileFetch<'_>,
        goes_on: &mut dyn FnMut(u64) -> bool,
    ) -> Result<String, FileFetchFailure> {
        let begin = || match fs::remove_file(file.into) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(FileFetchFailure::Disk),
            _ => Ok(()),
        };
        begin()?;
        let (mut from, mut in_parts) = (0, true);
        loop {
            let ended = self.attempt(file, from, goes_on)?;
            let there = length(file.into);
            let failure = match ended {
                Ended::Answered(200 | 206, address) if there == file.bytes => {
                    return if goes_on(there) { Ok(host(&address)) } else { Err(FileFetchFailure::Cancelled) };
                }
                Ended::Answered(200 | 206, _) if there > file.bytes => return Err(FileFetchFailure::OtherFile),
                Ended::Answered(200 | 206, _) => FileFetchFailure::Broken,
                Ended::Answered(status, _) => return Err(FileFetchFailure::Status(status)),
                Ended::Whole if in_parts => {
                    begin()?;
                    (from, in_parts) = (0, false);
                    continue;
                }
                Ended::Whole => FileFetchFailure::Broken,
                Ended::Failed(failure) => failure,
            };
            if !in_parts || there <= from || there >= file.bytes {
                return Err(failure);
            }
            from = there;
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::test_server::{Reply, TestServer};
    use super::*;

    /// A place for one file, gone with the test.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("cp-fetch-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn file(&self) -> PathBuf {
            self.0.join("file.part")
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    fn raw(head: &str, body: &str) -> Reply {
        Reply::Raw(format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n{body}").into_bytes())
    }

    fn fetch(
        server: &TestServer,
        into: &Path,
        bytes: u64,
        mut goes_on: impl FnMut(u64) -> bool,
    ) -> Result<String, FileFetchFailure> {
        let url = HttpUrl::parse(&format!("http://127.0.0.1:{}/releases/a%2Bb.bin", server.port)).unwrap();
        CurlFileFetcher::default().fetch_file(FileFetch { url: &url, into, bytes }, &mut goes_on)
    }

    #[test]
    fn a_file_is_followed_to_where_it_is_and_taken_up_again_where_it_broke_off() {
        let place = Place::new("whole");
        fs::write(place.file(), "what an earlier attempt left").unwrap();
        let server = TestServer::start(vec![
            raw("302 Found\r\nLocation: /elsewhere/file", "not the file"),
            raw("200 OK\r\nContent-Length: 10\r\nAccept-Ranges: bytes", "01234"),
            raw("302 Found\r\nLocation: /elsewhere/file", "not the file"),
            raw("206 Partial Content\r\nContent-Length: 5\r\nContent-Range: bytes 5-9/10", "56789"),
        ]);
        let mut told = Vec::new();
        let from = fetch(&server, &place.file(), 10, |there| {
            told.push(there);
            true
        });
        assert_eq!(from.as_deref(), Ok("127.0.0.1"));
        assert_eq!(fs::read_to_string(place.file()).unwrap(), "0123456789");
        assert_eq!(told.last(), Some(&10));
        let ranges: Vec<_> = (0..4).map(|_| server.next_request().header("range")).collect();
        assert_eq!(ranges, [None, None, Some("bytes=5-".to_owned()), Some("bytes=5-".to_owned())]);
    }

    #[test]
    fn a_server_that_sends_whole_files_only_begins_anew_once() {
        let place = Place::new("anew");
        let whole = |body| raw("200 OK\r\nContent-Length: 10", body);
        let server = TestServer::start(vec![whole("01234"), whole("0123456789"), whole("0123456789")]);
        assert_eq!(fetch(&server, &place.file(), 10, |_| true).as_deref(), Ok("127.0.0.1"));
        assert_eq!(fs::read_to_string(place.file()).unwrap(), "0123456789");
        let server = TestServer::start(vec![whole("01234"), whole("0123456789"), whole("01234")]);
        assert_eq!(fetch(&server, &place.file(), 10, |_| true), Err(FileFetchFailure::Broken));
    }

    #[test]
    fn a_file_that_does_not_come_says_why() {
        let place = Place::new("not");
        let ended = |replies: Vec<Reply>| {
            let server = TestServer::start(replies);
            fetch(&server, &place.file(), 10, |_| true)
        };
        assert_eq!(ended(vec![raw("404 Not Found\r\nContent-Length: 2", "no")]), Err(FileFetchFailure::Status(404)));
        let longer = raw("200 OK\r\nContent-Length: 12", "0123456789ab");
        assert_eq!(ended(vec![longer]), Err(FileFetchFailure::OtherFile));
        assert_eq!(ended(vec![Reply::Close]), Err(FileFetchFailure::Broken));
        let elsewhere = raw("302 Found\r\nLocation: file:///etc/hosts", "");
        assert_eq!(ended(vec![elsewhere]), Err(FileFetchFailure::Broken), "only the network is followed");

        let nobody = TestServer::start(vec![Reply::Close]);
        let port = nobody.port;
        drop(nobody);
        let url = HttpUrl::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
        let file = place.file();
        let gone = FileFetch { url: &url, into: &file, bytes: 10 };
        let refused = CurlFileFetcher::default().fetch_file(gone, &mut |_| true);
        assert_eq!(refused, Err(FileFetchFailure::Unreachable));

        let server = TestServer::start(vec![Reply::Hang]);
        let started = Instant::now();
        assert_eq!(fetch(&server, &place.file(), 10, |_| false), Err(FileFetchFailure::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }
}
