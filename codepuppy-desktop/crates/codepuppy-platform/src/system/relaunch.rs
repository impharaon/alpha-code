//! Opens the application again once this process has ended.
//!
//! A small shell waits for that: it reads from a pipe whose other end only this process has, and hears its end
//! when the process is gone, however it went. An application opened before that would find the data root taken.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Mutex, PoisonError};

use super::SystemFailure;
use crate::process::start;
use crate::{HostTarget, host_target};

/// A new start of this application. Used on a lane.
pub trait RelaunchPort: Send + Sync {
    /// Has the application open again as soon as this process has ended, once however often it is asked for.
    fn once_ended(&self) -> Result<(), SystemFailure>;
}

/// What stays the same for a start in a home of its own: without it that would open in the home of the user.
const OF_ANOTHER_HOME: [&str; 2] = ["CFFIXED_USER_HOME", "HOME"];

/// Opens the application this process is.
#[derive(Debug)]
pub struct SystemRelaunch {
    /// The program and its arguments; empty where there is no shell to wait.
    opens: Vec<OsString>,
    is_arranged: Mutex<bool>,
}

impl SystemRelaunch {
    /// `program` is the running one, `arguments` what it is to be started with.
    pub fn new(program: &Path, arguments: Vec<OsString>) -> Self {
        let of_home = |name: &str| std::env::var_os(name);
        let opens = match host_target() {
            HostTarget::Windows => Vec::new(),
            _ => opens(program, arguments, of_home),
        };
        Self { opens, is_arranged: Mutex::default() }
    }
}

/// An application is opened by the system, as the user does it; a program that lies in none is started itself.
fn opens(program: &Path, arguments: Vec<OsString>, variable: impl Fn(&str) -> Option<OsString>) -> Vec<OsString> {
    let is_bundle = |part: &&Path| part.extension().is_some_and(|extension| extension == "app");
    let Some(bundle) = program.ancestors().find(is_bundle).filter(|_| host_target() == HostTarget::MacOs) else {
        return std::iter::once(program.into()).chain(arguments).collect();
    };
    let mut opens = vec![OsString::from("/usr/bin/open")];
    if variable(OF_ANOTHER_HOME[0]).is_some() {
        for (name, value) in OF_ANOTHER_HOME.iter().filter_map(|name| Some((name, variable(name)?))) {
            let mut set = OsString::from(format!("{name}="));
            set.push(value);
            opens.extend([OsString::from("--env"), set]);
        }
    }
    opens.push(bundle.into());
    if !arguments.is_empty() {
        opens.push(OsString::from("--args"));
        opens.extend(arguments);
    }
    opens
}

/// Has `opens` run once what is returned is closed.
fn arrange(opens: &[OsString]) -> io::Result<Option<ChildStdin>> {
    let mut waits = Command::new("/bin/sh");
    waits.args(["-c", "/bin/cat >/dev/null; exec \"$@\"", "sh"]).args(opens);
    waits.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // What ends this process from a terminal does not end it.
        waits.process_group(0);
    }
    Ok(start(&mut waits)?.stdin.take())
}

impl RelaunchPort for SystemRelaunch {
    fn once_ended(&self) -> Result<(), SystemFailure> {
        if self.opens.is_empty() {
            return Err(SystemFailure::Unsupported);
        }
        let mut is_arranged = self.is_arranged.lock().unwrap_or_else(PoisonError::into_inner);
        if !*is_arranged {
            // Closed by the end of the process and by nothing before.
            std::mem::forget(arrange(&self.opens)?);
            *is_arranged = true;
        }
        Ok(())
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn it_opens_once_the_process_has_ended_and_not_before() {
        let folder = std::env::temp_dir().join(format!("codepuppy-relaunch-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let opened = folder.join("it's opened");
        let ends = arrange(&["/usr/bin/touch".into(), opened.clone().into()]).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!opened.exists(), "this process has not ended");
        drop(ends);
        let until = Instant::now() + Duration::from_secs(20);
        while !opened.exists() {
            assert!(Instant::now() < until, "nothing opened it");
            std::thread::sleep(Duration::from_millis(10));
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn an_application_is_opened_by_the_system_with_what_it_was_started_with() {
        let program = Path::new("/Applications/Code Puppy.app/Contents/MacOS/Code Puppy");
        let words = |arguments: &[&str], home: Option<&str>| {
            let arguments = arguments.iter().map(OsString::from).collect();
            let opens = opens(program, arguments, |name| {
                home.map(|home| OsString::from(if name == "HOME" { home.to_owned() } else { format!("{home}/") }))
            });
            opens.into_iter().map(|word| word.into_string().unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(words(&[], None), ["/usr/bin/open", "/Applications/Code Puppy.app"]);
        assert_eq!(
            words(&["--workspace", "/a b"], None),
            ["/usr/bin/open", "/Applications/Code Puppy.app", "--args", "--workspace", "/a b"]
        );
        // One that was started in a home of its own stays there.
        let own = ["--env", "CFFIXED_USER_HOME=/own/", "--env", "HOME=/own", "/Applications/Code Puppy.app"];
        assert_eq!(words(&[], Some("/own"))[1..], own);
        let bare = opens(Path::new("/target/debug/codepuppy-desktop"), vec!["--data-root=/r".into()], |_| None);
        assert_eq!(bare, ["/target/debug/codepuppy-desktop", "--data-root=/r"].map(OsString::from));
    }
}
