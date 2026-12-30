//! Starts the application when something is due while it does not run: jobs of the user's `launchd`.
//!
//! The released client has none, so what is due while it is closed is skipped there. `launchd` starts a
//! job at its local times and once after a sleep over them. It wakes no computer, and it does not make up
//! for the time a computer was off.
//!
//! A job is no second host. What it starts brings [`WAKE_LINK`] to the process that runs on the data root,
//! or is that process when there is none. `launchd` ends the process of a job whenever the job is replaced
//! or removed, which would be the application itself once a wake became it. So the program of a job first
//! starts itself beside it ([`step_out_of_job`]).

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::SystemFailure;
use super::new_file::put_in_place;
use crate::crypto::sha256;
use crate::hardening::{restrict_file_to_owner, sync_directory};
use crate::process::start;
use crate::single_instance::HandedLaunch;
use crate::subprocess::{RunError, ToolRun, run};
use crate::{HostTarget, host_target};

/// What a wake hands to the application that runs: it looks at what is due and shows nothing.
pub const WAKE_LINK: &str = "codepuppy://scheduled-wake";

/// How long one answer of `launchctl` may take.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// How long a job that is replaced has to end before the new one is given up, and how often that is tried.
const REPLACED_WITHIN: Duration = Duration::from_secs(3);
const TRY_AGAIN: Duration = Duration::from_millis(50);
/// What `launchctl print` ends with when it has no such job. Any other failure says nothing about the job.
const NO_SUCH_JOB: i32 = 113;
/// Tells the jobs the system has from those that are only written down: it says of a job what the program is
/// started with, and this holds the digest of all the rest. The program of a job knows by it that it is one.
const MARK: &str = "CODEPUPPY_WAKE_JOB";
const OUTPUT_CAP: usize = 4 * 1024 * 1024;

/// Where the system reads the jobs of a user from.
const AGENTS_IN_HOME: &str = "Library/LaunchAgents";

/// What the label of every job of `application` begins with.
fn label_prefix(application: &str) -> String {
    format!("{application}.wake.")
}

/// What the path of every job of this application, whatever its channel, begins with below the home of its
/// user.
pub fn jobs_in_home() -> [String; 3] {
    crate::data_root::ELECTRON_DATA_DIRS.map(|application| format!("{AGENTS_IN_HOME}/{}", label_prefix(application)))
}

/// Registers what is due with the system. Used on a lane.
pub trait ScheduledWakePort: Send + Sync {
    /// Registers `job`, in the place of the one that has its name. When the system refuses it, that one
    /// stays. One the system has just so already is left alone. So the application registers its jobs at
    /// every start: that is what puts right one whose program moved, or whose replacement was broken off.
    fn register(&self, job: &WakeJob) -> Result<(), SystemFailure>;
    /// Removes the job `name`. One that is not there is removed.
    fn remove(&self, name: &WakeName) -> Result<(), SystemFailure>;
    /// The jobs of this application, by name.
    fn registered(&self) -> Result<Vec<RegisteredWake>, SystemFailure>;
}

/// The name of a job among those of this application: ASCII letters, digits and `-`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WakeName(String);

impl WakeName {
    pub fn new(name: &str) -> Option<Self> {
        let fits =
            (1..=64).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        fits.then(|| Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A program that is started at `times`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WakeJob {
    pub name: WakeName,
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub times: WakeTimes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WakeTimes {
    /// Again and again, this many minutes after the last time.
    Every { minutes: u32 },
    /// At each of these times of the clock on the wall.
    At(Vec<WakeTime>),
}

/// A time of the clock on the wall. A part that is `None` may be anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WakeTime {
    /// 1 to 12.
    pub month: Option<u8>,
    /// 1 to 31.
    pub day: Option<u8>,
    /// 0 is Monday and 6 is Sunday.
    pub weekday: Option<u8>,
    pub hour: Option<u8>,
    pub minute: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredWake {
    pub name: WakeName,
    pub state: WakeState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeState {
    /// The system starts it when it is due.
    Armed,
    /// It is written down and the system does not have it, so nothing starts before the next login.
    NotLoaded,
    /// The user turned it off in the system settings.
    TurnedOff,
    /// The system has it, and the program it starts is not there any more: the application was moved.
    /// Registered again, it is armed.
    ProgramGone,
}

/// What the program of a job brings to the application that runs.
pub fn wake_launch() -> HandedLaunch {
    HandedLaunch { workspace: None, deep_links: vec![WAKE_LINK.to_owned()] }
}

/// To be called first by a program that a job may have started. `true` when one has: the program runs once
/// more beside the job now, and this process has nothing left to do.
pub fn step_out_of_job() -> io::Result<bool> {
    if std::env::var_os(MARK).is_none() {
        return Ok(false);
    }
    let mut beside = Command::new(std::env::current_exe()?);
    beside.args(std::env::args_os().skip(1)).env_remove("XPC_SERVICE_NAME").env_remove(MARK);
    beside.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // The system ends the group of the job with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut beside, 0);
    start(&mut beside)?;
    Ok(true)
}

/// The jobs of one application in `~/Library/LaunchAgents`.
#[derive(Clone, Debug)]
pub struct LaunchdWakes {
    application: String,
    agents: PathBuf,
    launchctl: PathBuf,
    /// The home folder these jobs are for. The system has one set of jobs for each user, wherever a process
    /// was told that the home folder is: one in a home of its own must not change those of the user.
    home: Option<PathBuf>,
    /// Where the system has the jobs of this user, once it was asked.
    domain: Arc<OnceLock<String>>,
    /// Held for as long as a job is replaced or removed: one that fails puts back what was there before it.
    changes: Arc<Mutex<()>>,
}

impl LaunchdWakes {
    /// Jobs of the application with this bundle identifier, written down in the folder `agents`.
    pub fn new(application: &str, agents: PathBuf) -> Self {
        Self {
            application: application.to_owned(),
            agents,
            launchctl: PathBuf::from("/bin/launchctl"),
            home: None,
            domain: Arc::default(),
            changes: Arc::default(),
        }
    }

    /// The jobs of the application for the user whose home folder is `home`. While the system says that it
    /// is another one, this is `Unsupported`.
    pub fn of_user(application: &str, home: &Path) -> Self {
        Self { home: Some(home.to_path_buf()), ..Self::new(application, home.join(AGENTS_IN_HOME)) }
    }

    fn prefix(&self) -> String {
        label_prefix(&self.application)
    }

    fn label(&self, name: &WakeName) -> String {
        format!("{}{}", self.prefix(), name.as_str())
    }

    fn file(&self, label: &str) -> PathBuf {
        self.agents.join(format!("{label}.plist"))
    }

    /// The jobs of the user this runs for, for as long as that user is logged in.
    fn domain(&self) -> Result<String, SystemFailure> {
        if let Some(known) = self.domain.get() {
            return Ok(known.clone());
        }
        if host_target() != HostTarget::MacOs {
            return Err(SystemFailure::Unsupported);
        }
        let user = self.answer(["manageruid"])?;
        let user = user.trim();
        if user.is_empty() || !user.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(SystemFailure::Unknown);
        }
        if let Some(home) = &self.home
            && fs::canonicalize(home)? != fs::canonicalize(home_of(user)?)?
        {
            return Err(SystemFailure::Unsupported);
        }
        Ok(self.domain.get_or_init(|| format!("gui/{user}")).clone())
    }

    fn one_at_a_time(&self) -> MutexGuard<'_, ()> {
        self.changes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has `launchd` drop the job `label` and start the one written down in `file` when it is due.
    fn load(&self, label: &str, file: &Path) -> Result<(), SystemFailure> {
        self.unload(label)?;
        let domain = self.domain()?;
        let until = Instant::now() + REPLACED_WITHIN;
        loop {
            let bootstrap = [OsString::from("bootstrap"), domain.clone().into(), file.into()];
            if self.ask(bootstrap)?.code == Some(0) {
                return Ok(());
            }
            // It says "5" to everything, also while the job it had still ends.
            if self.is_turned_off(label)? {
                return Err(SystemFailure::NotPermitted);
            }
            if Instant::now() >= until {
                return Err(SystemFailure::Unknown);
            }
            thread::sleep(TRY_AGAIN);
        }
    }

    fn unload(&self, label: &str) -> Result<(), SystemFailure> {
        let service = format!("{}/{label}", self.domain()?);
        if self.ask(["bootout", &service])?.code == Some(0) || self.loaded(label)?.is_none() {
            Ok(())
        } else {
            Err(SystemFailure::Unknown)
        }
    }

    /// What the system says of the job `label`; `None` when it does not have it.
    fn loaded(&self, label: &str) -> Result<Option<String>, SystemFailure> {
        let said = self.ask(["print", &format!("{}/{label}", self.domain()?)])?;
        match said.code {
            Some(0) => Ok(Some(said.text)),
            Some(NO_SUCH_JOB) => Ok(None),
            _ => Err(SystemFailure::Unknown),
        }
    }

    fn is_turned_off(&self, label: &str) -> Result<bool, SystemFailure> {
        Ok(is_disabled(&self.answer(["print-disabled", &self.domain()?])?, label))
    }

    /// What `launchctl` answers. A question it fails at has none.
    fn answer(&self, arguments: impl IntoIterator<Item = impl Into<OsString>>) -> Result<String, SystemFailure> {
        let said = self.ask(arguments)?;
        if said.code == Some(0) { Ok(said.text) } else { Err(SystemFailure::Unknown) }
    }

    fn ask(&self, arguments: impl IntoIterator<Item = impl Into<OsString>>) -> Result<Said, SystemFailure> {
        ask(&self.launchctl, arguments)
    }
}

/// What `program` of the system answers to `arguments`.
fn ask(program: &Path, arguments: impl IntoIterator<Item = impl Into<OsString>>) -> Result<Said, SystemFailure> {
    let said = run(ToolRun {
        program,
        args: arguments.into_iter().map(Into::into).collect(),
        stdin: Vec::new(),
        timeout: ANSWERS_WITHIN,
        stdout_cap: OUTPUT_CAP,
    });
    match said {
        // Half an answer is none.
        Ok(said) if said.truncated => Err(SystemFailure::Unknown),
        Ok(said) => Ok(Said { code: said.status.code(), text: String::from_utf8_lossy(&said.stdout).into_owned() }),
        Err(RunError::Spawn(kind)) => Err(io::Error::from(kind).into()),
        Err(RunError::TimedOut | RunError::Wait(_)) => Err(SystemFailure::Unknown),
    }
}

/// The home folder the system has on record for the user with this number.
fn home_of(user: &str) -> Result<PathBuf, SystemFailure> {
    let said = ask(Path::new("/usr/bin/dscacheutil"), ["-q", "user", "-a", "uid", user])?;
    let home = said.text.lines().find_map(|line| line.strip_prefix("dir: "));
    home.map(PathBuf::from).ok_or(SystemFailure::Unknown)
}

impl ScheduledWakePort for LaunchdWakes {
    fn register(&self, job: &WakeJob) -> Result<(), SystemFailure> {
        // The system would take it and fail at each of its times.
        fs::metadata(&job.program)?;
        let label = self.label(&job.name);
        let mark = sha256(plist(job, &label, &self.application, None)?.as_bytes()).to_hex();
        let written = plist(job, &label, &self.application, Some(&mark))?;
        let _held = self.one_at_a_time();
        // Nothing is written down for a user whose jobs these are not.
        self.domain()?;
        fs::create_dir_all(&self.agents)?;
        let file = self.file(&label);
        // The system tells the user of every job that is loaded, so one that is there stays.
        let is_there = self.loaded(&label)?.is_some_and(|there| there.contains(&mark));
        // What was there is put back when the system refuses the new one, so it has to be known first.
        let before = match fs::read(&file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            before => Some(before?),
        };
        if before.as_deref() != Some(written.as_bytes()) {
            write_down(&file, written.as_bytes())?;
        }
        if is_there {
            return Ok(());
        }
        let loaded = self.load(&label, &file);
        if loaded.is_err() {
            match before {
                Some(before) => {
                    if write_down(&file, &before).is_ok() {
                        self.load(&label, &file).ok();
                    }
                }
                None => drop(fs::remove_file(&file)),
            }
        }
        loaded
    }

    fn remove(&self, name: &WakeName) -> Result<(), SystemFailure> {
        let label = self.label(name);
        let _held = self.one_at_a_time();
        self.domain()?;
        // First what it would be loaded from at the next login. The system keeps what it has, whatever
        // becomes of that.
        match fs::remove_file(self.file(&label)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        self.unload(&label)
    }

    fn registered(&self) -> Result<Vec<RegisteredWake>, SystemFailure> {
        let prefix = self.prefix();
        let named = |label: &str| label.strip_prefix(&prefix).and_then(WakeName::new);
        let written = match fs::read_dir(&self.agents) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            entries => entries?.collect::<io::Result<Vec<_>>>()?,
        };
        let written = written.into_iter().filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            named(file.strip_suffix(".plist")?)
        });
        // A job stays loaded until the logout when only its file was removed.
        let listed = self.answer(["list"])?;
        let loaded = listed.lines().filter_map(|line| line.rsplit('\t').next().and_then(named));
        let mut names: Vec<WakeName> = written.chain(loaded).collect();
        names.sort();
        names.dedup();
        let disabled = self.answer(["print-disabled", &self.domain()?])?;
        let state = |name: &WakeName| -> Result<WakeState, SystemFailure> {
            let label = self.label(name);
            let loaded = self.loaded(&label)?;
            Ok(match loaded {
                _ if is_disabled(&disabled, &label) => WakeState::TurnedOff,
                None => WakeState::NotLoaded,
                Some(job) if program_of(&job)?.is_file() => WakeState::Armed,
                Some(_) => WakeState::ProgramGone,
            })
        };
        names.into_iter().map(|name| Ok(RegisteredWake { state: state(&name)?, name })).collect()
    }
}

struct Said {
    /// What it ended with, unless a signal ended it.
    code: Option<i32>,
    text: String,
}

/// The program of the job `launchctl print` said `text` of.
fn program_of(text: &str) -> Result<&Path, SystemFailure> {
    let program = text.lines().find_map(|line| line.trim_start().strip_prefix("program = "));
    program.map(Path::new).ok_or(SystemFailure::Unknown)
}

/// Whether `launchctl print-disabled` lists `label` as one that does not run: `"label" => disabled`, and
/// `=> true` before macOS 14.
fn is_disabled(listed: &str, label: &str) -> bool {
    let quoted = format!("\"{label}\" => ");
    listed
        .lines()
        .filter_map(|line| line.trim().strip_prefix(&quoted))
        .any(|state| matches!(state, "disabled" | "true"))
}

/// Puts `bytes` in the place of `file` in one step. The system refuses a job others may write.
fn write_down(file: &Path, bytes: &[u8]) -> io::Result<()> {
    put_in_place(file, |beside, mut written| {
        restrict_file_to_owner(beside)?;
        written.write_all(bytes)?;
        written.sync_all()
    })?;
    file.parent().map_or(Ok(()), sync_directory)
}

/// The property list `launchd` reads `job` from (`man launchd.plist`), with its [`MARK`].
fn plist(job: &WakeJob, label: &str, application: &str, mark: Option<&str>) -> Result<String, SystemFailure> {
    let program = job.program.to_str().ok_or(SystemFailure::Unsupported)?;
    let arguments = std::iter::once(program).chain(job.arguments.iter().map(String::as_str));
    let arguments: String = arguments.map(string).collect();
    let due = match &job.times {
        WakeTimes::Every { minutes } => {
            format!("<key>StartInterval</key><integer>{}</integer>", u64::from(*minutes) * 60)
        }
        WakeTimes::At(times) => {
            let times: String = times.iter().map(calendar).collect();
            format!("<key>StartCalendarInterval</key><array>{times}</array>")
        }
    };
    let mark =
        mark.map(|mark| format!("<key>EnvironmentVariables</key><dict><key>{MARK}</key>{}</dict>", string(mark)));
    // The system settings show the job under the name of the application it belongs to.
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict><key>Label</key>{}<key>AssociatedBundleIdentifiers</key>{}\
         <key>ProgramArguments</key><array>{arguments}</array>{due}{}</dict></plist>\n",
        string(label),
        string(application),
        mark.unwrap_or_default(),
    ))
}

fn calendar(time: &WakeTime) -> String {
    // It counts the days of the week from Sunday.
    let weekday = time.weekday.map(|day| (day + 1) % 7);
    let parts =
        [("Month", time.month), ("Day", time.day), ("Weekday", weekday), ("Hour", time.hour), ("Minute", time.minute)];
    let parts = parts.into_iter().filter_map(|(key, value)| Some((key, value?)));
    let parts: String = parts.map(|(key, value)| format!("<key>{key}</key><integer>{value}</integer>")).collect();
    format!("<dict>{parts}</dict>")
}

fn string(text: &str) -> String {
    format!("<string>{}</string>", text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
}

#[cfg(test)]
mod tests;
