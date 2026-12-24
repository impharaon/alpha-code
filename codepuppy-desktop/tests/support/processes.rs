//! Processes a test starts: the real program, or this test binary once more in a part of its own.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use codepuppy_platform::{HostTarget, host_target};

/// What a program started by a test may not reach on macOS: the window server, so that it never shows a
/// window to whoever sits at this computer or takes the focus from them, and their key chain. It may ask the
/// system what runs, as it does without this.
pub const NO_SCREEN: &str = r#"(version 1)(allow default)(deny mach-lookup (global-name-regex #"(?i)windowserver|launchservices|coreservicesd|dock|appleevents|securityd|securityserver"))(allow process-exec (with no-sandbox) (literal "/bin/ps"))"#;

/// How long a launch may take to end by itself. One that opened a second host does not.
pub const ENDS_WITHIN: Duration = Duration::from_secs(20);

/// A process of a test. It ends with the test.
pub struct Started(pub Child);

impl Started {
    /// How it ended, or `None` when it still runs after `within`. `meanwhile` is run until then.
    pub fn ended(&mut self, within: Duration, mut meanwhile: impl FnMut()) -> Option<ExitStatus> {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if let Some(status) = self.0.try_wait().unwrap() {
                return Some(status);
            }
            meanwhile();
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Opens the application at `program` for a window on `data_root`, as a user or the system does.
pub fn open_application(program: &Path, data_root: &str, arguments: &[&str]) -> Started {
    let mut command = if host_target() == HostTarget::MacOs {
        let mut confined = Command::new("/usr/bin/sandbox-exec");
        confined.args(["-p", NO_SCREEN]).arg(program);
        confined
    } else {
        Command::new(program)
    };
    command.args(["--data-root", data_root]).args(arguments);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Started(command.spawn().unwrap())
}
