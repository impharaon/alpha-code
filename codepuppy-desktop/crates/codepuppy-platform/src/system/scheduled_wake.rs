//! Starts the application when something is due while it does not run: jobs of the user's `launchd`.
//!
//! The released client has none, so what is due while it is closed is skipped there. `launchd` starts a
//! job at its local times and once after a sleep over them. It wakes no computer, and it does not make up
//! for the time a computer was off.
//!
//! A job is no second host. What it starts brings [`WAKE_LINK`] to the process that runs on the data root,
//! or is that process when there is none. `launchd` ends the process of a job whenever the job is replaced
//! or removed, which would be the application itself once a wake became it. So the program of a job first
//! starts itself beside it ([`LaunchdWakes::step_out_of_job`]).

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::SystemFailure;
use crate::hardening::{restrict_file_to_owner, sync_directory};
use crate::single_instance::{HandedLaunch, InstanceClaim};
use crate::subprocess::{RunError, ToolRun, run};
use crate::{HostTarget, host_target};

/// What a wake hands to the application that runs: it looks at what is due and shows nothing.
pub const WAKE_LINK: &str = "codepuppy://scheduled-wake";

/// How long one answer of `launchctl` may take.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// How long a job that is replaced has to end before the new one is given up, and how often that is tried.
const REPLACED_WITHIN: Duration = Duration::from_secs(3);
const TRY_AGAIN: Duration = Duration::from_millis(50);
const OUTPUT_CAP: usize = 4 * 1024 * 1024;

/// Registers what is due with the system. Used on a lane.
pub trait ScheduledWakePort: Send + Sync {
    /// Registers `job`, in the place of the one that has its name. When the system refuses it, that one
    /// stays.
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeTime {
    /// 1 to 12.
    pub month: Option<u8>,
    /// 1 to 31.
    pub day: Option<u8>,
    /// 0 is Monday and 6 is Sunday.
    pub weekday: Option<u8>,
    pub hour: u8,
    pub minute: u8,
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
}

/// What the program of a job brings to the application that runs.
pub fn wake_launch() -> HandedLaunch {
    HandedLaunch { workspace: None, deep_links: vec![WAKE_LINK.to_owned()] }
}

/// What the program of a job ends with after [`wake_launch`] was brought. `None`: nobody runs, and it is the
/// one process of the data root now.
pub const fn wake_exit_code(claim: &InstanceClaim) -> Option<u8> {
    /// `EX_TEMPFAIL`: the data root is in use by a process that does not answer.
    const IN_USE: u8 = 75;
    match claim {
        InstanceClaim::First(_) => None,
        InstanceClaim::HandedOver => Some(0),
        _ => Some(IN_USE),
    }
}

/// The jobs of one application in `~/Library/LaunchAgents`.
#[derive(Clone, Debug)]
pub struct LaunchdWakes {
    application: String,
    agents: PathBuf,
    launchctl: PathBuf,
}

impl LaunchdWakes {
    /// Jobs of the application with this bundle identifier, written down in the folder `agents`.
    pub fn new(application: &str, agents: PathBuf) -> Self {
        Self { application: application.to_owned(), agents, launchctl: PathBuf::from("/bin/launchctl") }
    }

    /// To be called first by a program that may have been started by a job. `true` when it was: it runs
    /// once more beside the job now, and this process has nothing left to do.
    pub fn step_out_of_job(&self) -> io::Result<bool> {
        const JOB: &str = "XPC_SERVICE_NAME";
        if !std::env::var(JOB).is_ok_and(|job| job.starts_with(&self.prefix())) {
            return Ok(false);
        }
        let mut beside = Command::new(std::env::current_exe()?);
        beside.args(std::env::args_os().skip(1)).env_remove(JOB);
        beside.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // The system ends the group of the job with it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut beside, 0);
        beside.spawn()?;
        Ok(true)
    }

    fn prefix(&self) -> String {
        format!("{}.wake.", self.application)
    }

    fn label(&self, name: &WakeName) -> String {
        format!("{}{}", self.prefix(), name.as_str())
    }

    fn file(&self, label: &str) -> PathBuf {
        self.agents.join(format!("{label}.plist"))
    }

    /// The jobs of the user who has the folder, for as long as that user is logged in.
    fn domain(&self) -> Result<String, SystemFailure> {
        if host_target() != HostTarget::MacOs {
            return Err(SystemFailure::Unsupported);
        }
        #[cfg(unix)]
        return Ok(format!("gui/{}", std::os::unix::fs::MetadataExt::uid(&fs::metadata(&self.agents)?)));
        #[cfg(not(unix))]
        Err(SystemFailure::Unsupported)
    }

    /// Has `launchd` drop the job `label` and start the one written down in `file` when it is due.
    fn load(&self, label: &str, file: &Path) -> Result<(), SystemFailure> {
        self.unload(label)?;
        let domain = self.domain()?;
        let until = Instant::now() + REPLACED_WITHIN;
        loop {
            let bootstrap = [OsString::from("bootstrap"), domain.clone().into(), file.into()];
            if self.ask(bootstrap)?.succeeded {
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
        if self.ask(["bootout", &service])?.succeeded || !self.is_loaded(label)? {
            Ok(())
        } else {
            Err(SystemFailure::Unknown)
        }
    }

    fn is_loaded(&self, label: &str) -> Result<bool, SystemFailure> {
        Ok(self.ask(["print", &format!("{}/{label}", self.domain()?)])?.succeeded)
    }

    fn is_turned_off(&self, label: &str) -> Result<bool, SystemFailure> {
        Ok(is_disabled(&self.ask(["print-disabled", &self.domain()?])?.text, label))
    }

    fn ask(&self, arguments: impl IntoIterator<Item = impl Into<OsString>>) -> Result<Said, SystemFailure> {
        let said = run(ToolRun {
            program: &self.launchctl,
            args: arguments.into_iter().map(Into::into).collect(),
            stdin: Vec::new(),
            timeout: ANSWERS_WITHIN,
            stdout_cap: OUTPUT_CAP,
        });
        match said {
            Ok(said) => {
                Ok(Said { succeeded: said.status.success(), text: String::from_utf8_lossy(&said.stdout).into_owned() })
            }
            Err(RunError::Spawn(kind)) => Err(io::Error::from(kind).into()),
            Err(RunError::TimedOut | RunError::Wait(_)) => Err(SystemFailure::Unknown),
        }
    }
}

impl ScheduledWakePort for LaunchdWakes {
    fn register(&self, job: &WakeJob) -> Result<(), SystemFailure> {
        // The system would take it and fail at each of its times.
        fs::metadata(&job.program)?;
        let label = self.label(&job.name);
        let written = plist(job, &label, &self.application)?;
        fs::create_dir_all(&self.agents)?;
        let file = self.file(&label);
        let before = fs::read(&file).ok();
        // The system tells the user of every job that is loaded, so one that is there stays.
        if before.as_deref() == Some(written.as_bytes()) && self.is_loaded(&label)? {
            return Ok(());
        }
        write_down(&file, written.as_bytes())?;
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
        // First what it would be loaded from at the next login.
        match fs::remove_file(self.file(&label)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ if !self.agents.is_dir() => return Ok(()),
            _ => {}
        }
        self.unload(&label)
    }

    fn registered(&self) -> Result<Vec<RegisteredWake>, SystemFailure> {
        let prefix = self.prefix();
        let entries = match fs::read_dir(&self.agents) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let named = |label: &str| label.strip_prefix(&prefix).and_then(WakeName::new);
        let written = entries.filter_map(|entry| {
            let file = entry.ok()?.file_name().into_string().ok()?;
            named(file.strip_suffix(".plist")?)
        });
        // A job stays loaded until the logout when only its file was removed.
        let listed = self.ask(["list"])?.text;
        let loaded: Vec<WakeName> =
            listed.lines().filter_map(|line| line.rsplit('\t').next().and_then(named)).collect();
        let mut names: Vec<WakeName> = written.chain(loaded.iter().cloned()).collect();
        names.sort();
        names.dedup();
        let disabled = self.ask(["print-disabled", &self.domain()?])?.text;
        let state = |name: &WakeName| {
            if is_disabled(&disabled, &self.label(name)) {
                WakeState::TurnedOff
            } else if loaded.contains(name) {
                WakeState::Armed
            } else {
                WakeState::NotLoaded
            }
        };
        Ok(names.into_iter().map(|name| RegisteredWake { state: state(&name), name }).collect())
    }
}

struct Said {
    succeeded: bool,
    text: String,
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
    let next = file.with_extension("next");
    let mut written = fs::File::create(&next)?;
    let done = restrict_file_to_owner(&next)
        .and_then(|()| written.write_all(bytes))
        .and_then(|()| written.sync_all())
        .and_then(|()| fs::rename(&next, file))
        .and_then(|()| file.parent().map_or(Ok(()), sync_directory));
    if done.is_err() {
        fs::remove_file(&next).ok();
    }
    done
}

/// The property list `launchd` reads `job` from (`man launchd.plist`).
fn plist(job: &WakeJob, label: &str, application: &str) -> Result<String, SystemFailure> {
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
    // The system settings show the job under the name of the application it belongs to.
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict><key>Label</key>{}<key>AssociatedBundleIdentifiers</key>{}\
         <key>ProgramArguments</key><array>{arguments}</array>{due}</dict></plist>\n",
        string(label),
        string(application),
    ))
}

fn calendar(time: &WakeTime) -> String {
    // It counts the days of the week from Sunday.
    let weekday = time.weekday.map(|day| (day + 1) % 7);
    let parts = [
        ("Month", time.month),
        ("Day", time.day),
        ("Weekday", weekday),
        ("Hour", Some(time.hour)),
        ("Minute", Some(time.minute)),
    ];
    let parts = parts.into_iter().filter_map(|(key, value)| Some((key, value?)));
    let parts: String = parts.map(|(key, value)| format!("<key>{key}</key><integer>{value}</integer>")).collect();
    format!("<dict>{parts}</dict>")
}

fn string(text: &str) -> String {
    format!("<string>{}</string>", text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
}

#[cfg(test)]
mod tests;
