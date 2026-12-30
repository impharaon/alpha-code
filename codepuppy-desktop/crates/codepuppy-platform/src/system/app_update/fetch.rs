//! One download through the system's `curl`, as it comes: a release is far larger than what an exchange of
//! [`crate::network::http`] keeps in memory, and what is on the disk already is not asked for again.

use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use super::UpdateFailure;
use crate::network::TransportFailure;
use crate::network::http::{HttpUrl, config_value, curl_failure};
use crate::process::start;

/// Seconds without an address, and seconds without a byte, after which a server is given up. A download
/// as a whole has no limit: how long it takes is the user's connection.
const CONNECTS_WITHIN: u32 = 15;
const SILENT_FOR: u32 = 30;
/// GitHub answers with the address of the file, and that server may name one more.
const REDIRECTS: u32 = 5;
/// curl: the server sends the whole file when a part is asked for.
const CANNOT_RESUME: i32 = 33;

/// Why a download ended early. What came before that is with the sink.
#[derive(Debug)]
pub(super) enum Cut {
    Network(TransportFailure),
    /// The server has no parts of this file, and nothing was sent.
    CannotResume,
    /// The sink did not want any more.
    Sink(UpdateFailure),
}

/// The process of one download. It does not outlive it.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // One that ended already is what this is for.
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Hands the bytes of `url` from the one at `from` to `sink`, at most `limit` of them. A redirect leads
/// from `https` to nothing else.
pub(super) fn fetch(
    curl: &Path,
    url: &HttpUrl,
    from: u64,
    limit: u64,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdateFailure>,
) -> Result<(), Cut> {
    let network = |failure| Cut::Network(failure);
    let address = config_value(url.as_str()).ok_or(network(TransportFailure::NotPermitted))?;
    let scheme = if url.is_https() { "=https" } else { "=http" };
    let mut config = format!(
        "url = {address}\nsilent\nfail\nlocation\nmax-redirs = {REDIRECTS}\nproto = \"{scheme}\"\n\
         proto-redir = \"{scheme}\"\nconnect-timeout = {CONNECTS_WITHIN}\nspeed-limit = 1\nspeed-time = {SILENT_FOR}\n\
         max-filesize = {limit}\nheader = \"Accept-Encoding: identity\"\n"
    );
    if from > 0 {
        config.push_str(&format!("continue-at = {from}\n"));
    }
    // `--disable` must come first: no user `.curlrc` may add options.
    let mut command = Command::new(curl);
    command.args(["--disable", "--config", "-"]);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let child = start(&mut command).map_err(|_| network(TransportFailure::NotPermitted))?;
    let mut running = Running(child);
    if let Some(mut stdin) = running.0.stdin.take() {
        // A curl that does not read it says why with its status.
        stdin.write_all(config.as_bytes()).ok();
    }
    let Some(mut stdout) = running.0.stdout.take() else { return Err(network(TransportFailure::NotPermitted)) };
    let mut buffer = vec![0u8; 256 * 1024];
    let mut left = limit;
    loop {
        let read = match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(network(TransportFailure::ConnectionLost)),
        };
        left = left.checked_sub(read as u64).ok_or(network(TransportFailure::ResponseTooLarge))?;
        sink(buffer.get(..read).unwrap_or_default()).map_err(Cut::Sink)?;
    }
    let status = running.0.wait().map_err(|_| network(TransportFailure::ConnectionLost))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(CANNOT_RESUME) => Err(Cut::CannotResume),
        code => Err(network(curl_failure(code))),
    }
}
