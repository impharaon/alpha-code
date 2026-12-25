//! What the login shell of the user exports. An application that was started from the Finder or the Dock has the
//! variables of the system alone, whose `PATH` leads to no program the user installed: in a terminal they have it
//! from the files of their shell. So the shell itself is asked, in a fence, and what it says counts from then on
//! (`packages/ui-mac/src/main/shell-env.ts`).
//!
//! What it says is for what runs in a fence, or for a program that was allowed by its name. A program this
//! process runs for itself is never looked for there: some of these folders are written in the fence too.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::Redacted;
use serde::{Deserialize, Serialize};

use crate::fence::SANDBOX_EXEC;
use crate::process::{ManagedChild, ProcessSpec};
use crate::proxy::proxy_variables;
use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target};

/// How long it may take to say it once.
const ANSWER: Duration = Duration::from_secs(5);
/// How long the rest of what it said is waited for once it has ended: a program it left running may hold the
/// pipe for good.
const REST: Duration = Duration::from_millis(200);
/// More than the system lets a program export.
const ANSWER_BYTES: usize = 1024 * 1024;
/// What the files of a shell may do that is only asked where it finds its programs: they write nothing and reach
/// nobody.
const WRITES_NOTHING: &str =
    "(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (subpath \"/dev\"))";
/// Where every program of the system is. The files of the shell add the rest.
const PATH_OF_THE_SYSTEM: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// What a shell of a terminal has before it reads its files. Nothing else is told to it: it would say it again,
/// and it would count as the user's.
const GIVEN: [&str; 14] = [
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TMPDIR",
    "SSH_AUTH_SOCK",
    "ZDOTDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "__CF_USER_TEXT_ENCODING",
];

static OF_THE_USER: RwLock<ShellExports> = RwLock::new(ShellExports(BTreeMap::new()));

/// The variable `name` as the user has it in a terminal: what their login shell exports, once it said so, before
/// what this process was started with.
pub fn user_variable(name: &str) -> Option<OsString> {
    let exported = OF_THE_USER.read().unwrap_or_else(PoisonError::into_inner).0.get(name).map(OsString::from);
    exported.or_else(|| std::env::var_os(name))
}

/// The folders a new terminal of the user whose home is `home` looks for programs in, as their shell says it now;
/// `None` when it adds none to those of the system or does not say. Used on a lane.
pub fn search_path(home: &Path) -> Option<String> {
    LoginShell::of_the_user(home)?.search_path()
}

/// Whether the files of a shell have no say about `name`: where this application and the engine keep what is
/// theirs was settled before they were read, and so was what this application does.
fn is_settled(name: &str) -> bool {
    const SETTLED: [&str; 9] = [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "BUN_INSTALL",
        "OPENCODE_CONFIG",
        "OPENCODE_CONFIG_DIR",
        "OPENCODE_DB",
    ];
    SETTLED.contains(&name) || name.starts_with("CODEPUPPY_")
}

/// The variables a login shell exports beyond those it was given.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ShellExports(BTreeMap<String, String>);

impl std::fmt::Debug for ShellExports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Users keep keys in there.
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl ShellExports {
    /// Of what `env -0` printed, that which the shell does not only pass on of `given`.
    fn of(printed: &[u8], given: &[(OsString, OsString)]) -> Self {
        // What does not end was cut off.
        let whole = printed.iter().rposition(|byte| *byte == 0).map_or(&[][..], |end| &printed[..end]);
        let is_given = |name: &str, value: &str| given.iter().any(|(known, had)| known == name && had == value);
        let variables = whole.split(|byte| *byte == 0).filter_map(|variable| {
            let (name, value) = std::str::from_utf8(variable).ok()?.split_once('=')?;
            // The files of a shell may greet the user, right before the first one.
            let name = name.rsplit('\n').next().filter(|name| !name.is_empty())?;
            (!is_settled(name) && !is_given(name, value)).then(|| (name.to_owned(), value.to_owned()))
        });
        Self(variables.collect())
    }

    /// Has [`user_variable`] tell these from now on, and none of those before.
    pub fn count(self) {
        *OF_THE_USER.write().unwrap_or_else(PoisonError::into_inner) = self;
    }
}

/// How one question ended.
enum Said {
    Exports(ShellExports),
    /// It does not know this way of being asked, or one of its files broke.
    Nothing,
    /// It was ended before it was done.
    TooLate,
}

/// The login shell of the user, and what it is asked in.
#[derive(Clone)]
pub struct LoginShell {
    program: PathBuf,
    home: PathBuf,
    /// The profile of the fence, where this system has one.
    fence: Option<String>,
    given: Vec<(OsString, OsString)>,
    limit: Duration,
}

impl std::fmt::Debug for LoginShell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Its way out is a secret.
        f.debug_struct("LoginShell").field("program", &self.program).field("home", &self.home).finish_non_exhaustive()
    }
}

impl LoginShell {
    /// That of the user whose home is `home`. `None` on Windows, where no program gets its variables from one,
    /// and for a shell that is not asked like the others.
    pub fn of_the_user(home: &Path) -> Option<Self> {
        if host_target() == HostTarget::Windows {
            return None;
        }
        let set = std::env::var_os("SHELL").map(PathBuf::from).filter(|shell| shell.is_absolute());
        let shell = set.or_else(recorded).unwrap_or_else(|| PathBuf::from("/bin/sh"));
        let given = GIVEN.iter().filter_map(|name| Some(((*name).into(), std::env::var_os(name)?)));
        Self::at(shell, home, given.collect())
    }

    /// The shell `program` of the user whose home is `home`, which is given `given` beside the usual.
    pub fn at(program: PathBuf, home: &Path, mut given: Vec<(OsString, OsString)>) -> Option<Self> {
        let is_nushell = program.file_name().is_some_and(|name| name.eq_ignore_ascii_case("nu"));
        given.push(("PATH".into(), PATH_OF_THE_SYSTEM.into()));
        given.push(("HOME".into(), home.into()));
        given.push(("SHELL".into(), program.clone().into()));
        (!is_nushell).then(|| Self { program, home: home.to_path_buf(), fence: None, given, limit: ANSWER })
    }

    /// In the fence `profile`, which it leaves through the proxy on `way_out` alone.
    #[must_use]
    pub fn fenced(mut self, profile: &str, way_out: Option<(u16, &Redacted<String>)>) -> Self {
        self.fence = Some(profile.to_owned());
        let proxies = way_out.map(|(port, credential)| proxy_variables(port, Some(credential))).unwrap_or_default();
        self.given.extend(proxies.into_iter().map(|(name, value)| (name.into(), value.into())));
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    fn search_path(self) -> Option<String> {
        self.fenced(WRITES_NOTHING, None).ask(|| true)?.0.remove("PATH")
    }

    /// What it exports: as the shell of a terminal that reads all of its files, or else as one that reads those
    /// of a login alone. `None` when it does not say so in time, and as soon as `is_waited_for` says no more.
    pub fn ask(&self, is_waited_for: impl Fn() -> bool) -> Option<ShellExports> {
        for mode in ["-il", "-l"] {
            match self.ask_as(mode, &is_waited_for) {
                Said::Exports(exports) => return Some(exports),
                Said::Nothing => {}
                Said::TooLate => return None,
            }
        }
        None
    }

    fn ask_as(&self, mode: &str, is_waited_for: &dyn Fn() -> bool) -> Said {
        let spec = match &self.fence {
            Some(profile) => {
                ProcessSpec::new(SANDBOX_EXEC, &self.home).arg("-p").arg(profile).arg(self.program.as_os_str())
            }
            None => ProcessSpec::new(&self.program, &self.home),
        };
        let spec = self.given.iter().fold(spec, |spec, (name, value)| spec.env(name, value));
        let Ok(mut child) = ManagedChild::spawn(&spec.arg(mode).arg("-c").arg("env -0")) else { return Said::Nothing };
        let deadline = Instant::now() + self.limit;
        drop(child.take_stdin());
        // What it complains about is read so that it never waits for that, and kept nowhere.
        let complaints = child.take_stderr().map(|pipe| follow(pipe, usize::MAX));
        let Some(printed) = child.take_stdout().map(|pipe| follow(pipe, ANSWER_BYTES)) else { return Said::Nothing };
        drop(complaints);
        let status = loop {
            match child.try_status() {
                Ok(Some(status)) => break status,
                Ok(None) if is_waited_for() && Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                Ok(None) => {
                    child.stop(Duration::ZERO);
                    return Said::TooLate;
                }
                Err(_) => return Said::Nothing,
            }
        };
        let mut said = Vec::new();
        while let Ok(part) = printed.recv_timeout(REST) {
            said.extend(part);
        }
        let exports = ShellExports::of(&said, &self.given);
        if status.success() && said.contains(&0) { Said::Exports(exports) } else { Said::Nothing }
    }
}

/// Reads `pipe` on a thread of its own up to its end, or until it told more than `cap` bytes.
fn follow(mut pipe: impl Read + Send + 'static, cap: usize) -> mpsc::Receiver<Vec<u8>> {
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let (mut chunk, mut left) = ([0_u8; 16 * 1024], cap);
        loop {
            match pipe.read(&mut chunk) {
                Ok(read) if read > 0 && read <= left => {
                    left -= read;
                    // Nobody listens to what it complains about.
                    tell.send(chunk[..read].to_vec()).ok();
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                _ => return,
            }
        }
    });
    told
}

/// The shell the system has on record for this user.
fn recorded() -> Option<PathBuf> {
    if host_target() != HostTarget::MacOs {
        return None;
    }
    let tool = ToolRun {
        program: Path::new("/usr/bin/id"),
        args: vec!["-P".into()],
        stdin: Vec::new(),
        timeout: Duration::from_secs(1),
        stdout_cap: 4096,
    };
    let output = run(tool).ok().filter(|output| output.status.success())?;
    let shell = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim_end().rsplit(':').next()?);
    shell.is_absolute().then_some(shell)
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs::{Permissions, create_dir_all, read_to_string, set_permissions, write};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// The home of a user, gone after the test.
    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("cp-login-shell-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let home = std::env::temp_dir().join(name);
            create_dir_all(&home).unwrap();
            Self(home.canonicalize().unwrap())
        }

        /// The shell `program` of this user, which was given `given`.
        fn shell(&self, program: &str, given: &[(&str, &str)]) -> LoginShell {
            let given = given.iter().map(|(name, value)| ((*name).into(), (*value).into()));
            LoginShell::at(program.into(), &self.0, given.collect()).unwrap()
        }

        /// A shell that is the program `text` of `sh`. It is asked as `$1`.
        fn made(&self, text: &str) -> LoginShell {
            let program = self.0.join("shell");
            write(&program, format!("#!/bin/sh\n{text}\n")).unwrap();
            set_permissions(&program, Permissions::from_mode(0o755)).unwrap();
            self.shell(program.to_str().unwrap(), &[])
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn told(exports: &ShellExports, name: &str) -> Option<String> {
        exports.0.get(name).cloned()
    }

    #[test]
    fn a_shell_says_what_its_files_export_and_nothing_it_was_given() {
        for (program, file) in [("/bin/sh", ".profile"), ("/bin/bash", ".bash_profile"), ("/bin/zsh", ".zshrc")] {
            if !Path::new(program).is_file() {
                continue;
            }
            let home = Home::new();
            let text = "echo 'Welcome back, a=b'\nexport PATH=\"$HOME/brew/bin:$PATH\" GOPATH=/go LANG=de_DE.UTF-8\n\
                export HOME=/elsewhere BUN_INSTALL=/bun XDG_DATA_HOME=/data CODEPUPPY_CDP=9222 LINES_OF='one\ntwo=2'\n";
            write(home.0.join(file), text).unwrap();
            let shell =
                home.shell(program, &[("LANG", "en_US.UTF-8"), ("TERM", "dumb"), ("HTTPS_PROXY", "http://own")]);
            let exports = shell.ask(|| true).unwrap();
            let path = told(&exports, "PATH").unwrap();
            let first = format!("{}/brew/bin:", home.0.display());
            assert!(path.starts_with(&first) && path.contains("/usr/bin"), "{program}: {path}");
            for (name, value) in [("GOPATH", "/go"), ("LANG", "de_DE.UTF-8"), ("LINES_OF", "one\ntwo=2")] {
                assert_eq!(told(&exports, name).as_deref(), Some(value), "{program}: {name}");
            }
            for name in ["HOME", "BUN_INSTALL", "XDG_DATA_HOME", "CODEPUPPY_CDP", "TERM", "HTTPS_PROXY", "SHELL"] {
                assert_eq!(told(&exports, name), None, "{program}: {name}");
            }
            assert!(!format!("{exports:?} {shell:?}").contains("de_DE"));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn where_a_terminal_finds_its_programs_is_asked_and_nothing_is_written() {
        let home = Home::new();
        let text = "echo hello; echo x >\"$HOME/written\"\nexport PATH=\"$HOME/.local/bin:$PATH\"\n";
        write(home.0.join(".zshrc"), text).unwrap();
        let said = home.shell("/bin/zsh", &[]).search_path().unwrap();
        assert!(said.starts_with(&format!("{}/.local/bin:", home.0.display())), "{said}");
        assert!(!home.0.join("written").exists(), "a file was written");
        assert_eq!(home.made("exit 1").search_path(), None);
    }

    #[test]
    fn what_a_shell_prints_is_read_whole_or_not_at_all() {
        let given = [("PATH".into(), "/bin".into())];
        let read = |printed: &[u8]| ShellExports::of(printed, &given).0.into_keys().collect::<Vec<_>>();
        assert_eq!(read(b"hello\n\nA=1\0B=\0PATH=/bin\0=x\0no\0C=cut o"), ["A", "B"]);
        assert_eq!(read(b"PATH=/own:/bin\0\xff=1\0"), ["PATH"]);
        assert_eq!(read(b"A=1"), Vec::<String>::new());
    }

    /// Where a shell cannot be asked as that of a terminal it may still say what a login alone gives it.
    #[test]
    fn a_shell_whose_files_break_is_asked_once_more_without_them() {
        let home = Home::new();
        let shell = home.made("echo \"$1\" >>\"$HOME/asked\"; [ \"$1\" = -il ] && exit 3; A=1 /usr/bin/env -0");
        assert_eq!(told(&shell.ask(|| true).unwrap(), "A").as_deref(), Some("1"));
        let silent = home.made("echo \"$1\" >>\"$HOME/asked\"; [ \"$1\" = -l ] && exit 3; exit 0");
        assert_eq!(silent.ask(|| true), None);
        assert_eq!(read_to_string(home.0.join("asked")).unwrap(), "-il\n-l\n-il\n-l\n");
        assert_eq!(home.shell("/no/such/shell", &[]).ask(|| true), None);
    }

    #[test]
    fn a_shell_that_hangs_or_that_nobody_waits_for_is_ended() {
        let home = Home::new();
        let mut shell = home.made("echo \"$1 $$\" >>\"$HOME/asked\"; sleep 600 & wait");
        let asked = || read_to_string(home.0.join("asked")).unwrap_or_default().lines().count();
        shell.limit = Duration::from_secs(1);
        let since = Instant::now();
        assert_eq!(shell.ask(|| true), None);
        assert!(since.elapsed() >= shell.limit);
        let before = asked();
        shell.limit = Duration::from_secs(600);
        assert_eq!(shell.ask(|| asked() == before), None);
        for asked in read_to_string(home.0.join("asked")).unwrap().lines() {
            let (mode, id) = asked.split_once(' ').unwrap();
            assert_eq!(mode, "-il", "it has no time for more");
            let left = std::process::Command::new("/bin/kill").args(["-0", "--", &format!("-{id}")]).output().unwrap();
            assert!(!left.status.success(), "{id} is left");
        }
    }

    /// The files of many a shell start something that stays, and it holds what the shell printed to.
    #[test]
    fn what_a_shell_leaves_running_is_not_waited_for() {
        let home = Home::new();
        let stays = "/usr/bin/perl -e 'use POSIX; exit if fork; setsid; sleep 8' &\nwait\nA=1 /usr/bin/env -0";
        let since = Instant::now();
        assert_eq!(told(&home.made(stays).ask(|| true).unwrap(), "A").as_deref(), Some("1"));
        assert!(since.elapsed() < Duration::from_secs(5), "{:?}", since.elapsed());
    }

    #[test]
    fn nushell_is_not_asked_and_a_user_without_a_shell_has_one_on_record() {
        for nushell in ["/opt/homebrew/bin/nu", "/usr/local/bin/NU"] {
            assert!(LoginShell::at(nushell.into(), Path::new("/"), Vec::new()).is_none());
        }
        if host_target() == HostTarget::MacOs {
            assert!(recorded().unwrap().is_file());
        }
    }
}
