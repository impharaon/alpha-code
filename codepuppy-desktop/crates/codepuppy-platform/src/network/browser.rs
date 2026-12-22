//! Opening a web page in the user's default browser. Only `https://` pages, or `http://` pages
//! on a loopback host, are handed to the system: a `file:`, `javascript:` or custom-scheme URL,
//! or one that could be read as a command-line option, never reaches the launcher.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use crate::network::http::HttpUrl;
use crate::subprocess::{ToolRun, run, windows_system_tool};

/// Deadline of the launcher itself; it returns once the browser was asked to open the page.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);

/// Why the page was not opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum BrowserError {
    #[error("only https pages, or http pages on a loopback host, are opened")]
    RefusedUrl,
    #[error("this system has no browser launcher")]
    Unavailable,
    #[error("the browser launcher failed")]
    LaunchFailed,
}

/// Opens a page in the user's default browser.
pub trait BrowserOpener: Send + Sync {
    fn open(&self, url: &HttpUrl) -> Result<(), BrowserError>;
}

/// The checks every launch passes, whatever the launcher.
pub fn check_browser_url(url: &HttpUrl) -> Result<(), BrowserError> {
    let text = url.as_str();
    if !(url.is_https() || url.is_loopback()) || text.starts_with('-') || text.contains(['"', '\'', '`', '\\']) {
        return Err(BrowserError::RefusedUrl);
    }
    Ok(())
}

/// The system launcher: `/usr/bin/open` on macOS, `rundll32 url.dll,FileProtocolHandler` on
/// Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemBrowserOpener {
    launcher: Option<(PathBuf, Vec<OsString>)>,
}

impl Default for SystemBrowserOpener {
    fn default() -> Self {
        let launcher = if cfg!(target_os = "macos") {
            Some((PathBuf::from("/usr/bin/open"), Vec::new()))
        } else if cfg!(target_os = "windows") {
            Some((windows_system_tool("rundll32.exe"), vec![OsString::from("url.dll,FileProtocolHandler")]))
        } else {
            None
        };
        Self { launcher }
    }
}

impl SystemBrowserOpener {
    /// A launcher running `program` with `leading` arguments before the URL.
    pub fn with_launcher(program: PathBuf, leading: Vec<OsString>) -> Self {
        Self { launcher: Some((program, leading)) }
    }
}

impl BrowserOpener for SystemBrowserOpener {
    fn open(&self, url: &HttpUrl) -> Result<(), BrowserError> {
        check_browser_url(url)?;
        let (program, leading) = self.launcher.as_ref().ok_or(BrowserError::Unavailable)?;
        let mut args = leading.clone();
        args.push(OsString::from(url.as_str()));
        let output = run(ToolRun { program, args, stdin: Vec::new(), timeout: LAUNCH_TIMEOUT, stdout_cap: 4096 })
            .map_err(|_| BrowserError::LaunchFailed)?;
        if output.status.success() { Ok(()) } else { Err(BrowserError::LaunchFailed) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn only_https_and_loopback_http_pages_are_opened() {
        let refused = SystemBrowserOpener::with_launcher(PathBuf::from("/nonexistent/launcher"), Vec::new());
        assert!(HttpUrl::parse("file:///etc/passwd").is_err(), "a file URL is not even a URL here");
        assert!(HttpUrl::parse("javascript:alert(1)").is_err());
        assert!(HttpUrl::parse("http://evil.example/").is_err());
        let quoted = HttpUrl::parse("https://web.example/auth?state=a\"b").unwrap();
        assert_eq!(refused.open(&quoted), Err(BrowserError::RefusedUrl));
        let fine = HttpUrl::parse("https://web.example/auth/authorize?state=s").unwrap();
        assert_eq!(refused.open(&fine), Err(BrowserError::LaunchFailed), "a valid URL reaches the launcher");
        assert_eq!(SystemBrowserOpener { launcher: None }.open(&fine), Err(BrowserError::Unavailable));
    }

    #[cfg(unix)]
    #[test]
    fn the_launcher_receives_the_url_as_its_last_argument() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("cp-fake-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("open");
        std::fs::write(&script, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", dir.join("argv").display()))
            .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let opener = SystemBrowserOpener::with_launcher(script, vec![OsString::from("url.dll,FileProtocolHandler")]);
        opener.open(&HttpUrl::parse("http://127.0.0.1:9/cb?x=1").unwrap()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("argv")).unwrap(),
            "url.dll,FileProtocolHandler\nhttp://127.0.0.1:9/cb?x=1\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
