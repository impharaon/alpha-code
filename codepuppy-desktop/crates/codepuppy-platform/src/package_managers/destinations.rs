//! Where an installation puts its programs. The manager says so itself, before the user is asked: the card names the
//! folder, that folder is opened for this one command, and there somebody looks afterwards whether a program came.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use codepuppy_permissions::free_writes::OpenPlace;

use super::command::{singles, static_word};
use super::homebrew::{first_executable, installation_of};
use super::installs::{assigned_name, global_install, last_part, parted, program_index, runs_as_written};
use super::{EnginePackageManagers, PlannedCommand, Variables};
use crate::fence::SANDBOX_EXEC;
use crate::fs_identity::{canonical_path, identity_of};
use crate::process::ProcessSpec;
use crate::subprocess::{ToolRun, printed_by, run};

/// How long the user waits for the manager to say where it installs, before the card comes without that. An npm that
/// has not run for a while takes seconds to start, and its installation would then begin as slowly.
const ANSWER: Duration = Duration::from_secs(20);
const ANSWER_BYTES: usize = 16 * 1024;

/// Where one installation of a command goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    /// The name of the manager.
    pub manager: &'static str,
    /// The program and its arguments, as the user agreed to them.
    pub words: Vec<String>,
    /// What it is asked to install, as the command names it.
    pub packages: Vec<String>,
    /// The folder it says.
    pub folder: PathBuf,
    /// Where in it the programs are found.
    pub programs: PathBuf,
    /// What it writes there itself, in the fence. Nothing where this process runs the manager.
    pub writes: Vec<OpenPlace>,
    /// Whether the user may write there at all.
    pub is_theirs: bool,
}

/// The words of `command`, when it is a single one and they mean what they say.
pub fn words_of(command: &str) -> Option<Vec<String>> {
    let read = singles(command)?;
    let [single] = read.as_slice() else { return None };
    single.words.iter().map(|word| static_word(word.raw)).collect()
}

impl EnginePackageManagers {
    /// Where the installations among `commands` go, each the words of a single command of a shell that starts in `cwd`.
    /// `fence` makes the profile a manager is asked in; without one it is not asked. An installation whose manager
    /// does not say it is left out.
    pub fn destinations(
        &self,
        commands: &[Vec<String>],
        cwd: &Path,
        fence: impl Fn() -> Option<String>,
    ) -> Vec<Destination> {
        let mut known: Vec<(Vec<String>, Option<String>)> = Vec::new();
        let found = commands.iter().filter_map(|words| {
            let mut ask = |question: Vec<String>, variables: &Variables| {
                if let Some((_, folder)) = known.iter().find(|(asked, _)| *asked == question) {
                    return folder.clone();
                }
                let folder = fence().and_then(|fence| says(&question, cwd, variables, &fence));
                known.push((question, folder.clone()));
                folder
            };
            self.destination(words, cwd, &mut ask)
        });
        found.collect()
    }

    fn destination(
        &self,
        words: &[String],
        cwd: &Path,
        ask: &mut dyn FnMut(Vec<String>, &Variables) -> Option<String>,
    ) -> Option<Destination> {
        let (in_front, words) = words.split_at(program_index(words));
        let program = words.first()?;
        let name = last_part(program);
        let own: Vec<&str> = [name].into_iter().chain(words.iter().skip(1).map(String::as_str)).collect();
        let (manager, args) = global_install(&own)?;
        let mut variables = self.0.setup.variables.clone();
        let (options, named) = parted(manager, args);
        let packages = named.iter().skip(manager.installs.verbs()).map(|name| (*name).to_owned()).collect();
        let (folder, programs, writes) = if manager.name() == "brew" {
            // Its folder is known. What stands in front of it says who runs it, not where it installs.
            let brew = installation_of(program, cwd, &variables, &self.0.setup.installations)?;
            (brew.prefix().to_path_buf(), brew.programs(), Vec::new())
        } else {
            let target = manager.target?;
            if !runs_as_written(in_front) {
                return None;
            }
            for given in in_front.iter().filter(|word| assigned_name(word).is_some()) {
                let (name, value) = given.split_once('=')?;
                if !manager.told_by.contains(&name) {
                    return None;
                }
                variables.insert(name.into(), value.into());
            }
            // It is started before the user agreed to anything, so it has to be the manager they have.
            let is_theirs = || first_executable(name, cwd, &variables).as_deref() == Some(Path::new(program));
            if program.contains('/') && !is_theirs() {
                return None;
            }
            let question = [program.as_str()].into_iter().chain(target.asked.iter().copied()).chain(options);
            let folder = ask(question.map(str::to_owned).collect(), &variables)?;
            let writes: Vec<_> = target.holds.iter().map(|held| held.of(&folder)).collect();
            (PathBuf::from(&folder), Path::new(&folder).join(target.programs), writes)
        };
        let written = writes.iter().map(|place| Path::new(place.path()));
        // Without the first of them it installs nothing, and the user finds it by the programs.
        let is_theirs = written.take(1).chain([programs.as_path()]).all(may_write);
        let (manager, words) = (manager.name(), words.to_vec());
        Some(Destination { manager, words, packages, folder, programs, writes, is_theirs })
    }
}

/// The folder a manager says when it is asked with `question` in `cwd` and in `fence`: what it prints last.
fn says(question: &[String], cwd: &Path, variables: &Variables, fence: &str) -> Option<String> {
    let (program, args) = question.split_first()?;
    let program = first_executable(program, cwd, variables)?;
    let spec = ProcessSpec::new(SANDBOX_EXEC, cwd).arg("-p").arg(fence).arg(program);
    let spec = args.iter().fold(spec, |spec, arg| spec.arg(arg));
    let spec = variables.iter().fold(spec, |spec, (name, value)| spec.env(name, value));
    let printed = printed_by(&spec, ANSWER, ANSWER_BYTES, &|| true).ok()?;
    let printed = String::from_utf8(printed).ok()?;
    let folder = printed.trim_end().lines().next_back()?.trim_end();
    Path::new(folder).is_absolute().then(|| folder.to_owned())
}

/// Whether the user of this computer may write `path`, or make it where it is not there: what the system says, which
/// no fence has a say in. Where nobody can tell, they may.
pub fn may_write(path: &Path) -> bool {
    let Some(there) = path.ancestors().find(|part| part.symlink_metadata().is_ok()) else { return true };
    let tool = ToolRun {
        program: Path::new("/bin/test"),
        args: vec!["-w".into(), there.into()],
        stdin: Vec::new(),
        timeout: Duration::from_secs(1),
        stdout_cap: 0,
    };
    run(tool).map_or(true, |tested| tested.status.success())
}

/// The programs in a folder, each by which file it is and when it was put there.
type Programs = BTreeMap<OsString, (Option<(u64, u64)>, Option<SystemTime>)>;

fn programs_in(folder: &Path) -> Programs {
    let there = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let programs = there.filter_map(|program| {
        let file = program.metadata().ok()?;
        Some((program.file_name(), (identity_of(&program.path(), &file).ok(), file.modified().ok())))
    });
    programs.collect()
}

/// An installation that runs, and what lay where it goes.
pub(super) struct Awaited {
    destination: Destination,
    before: Programs,
    is_kept: bool,
}

impl Awaited {
    /// `taken` are the commands this process runs for the same shell.
    pub fn begin<'a>(destination: Destination, mut taken: impl Iterator<Item = &'a PlannedCommand>) -> Self {
        let is_it =
            |command: &PlannedCommand| [&command.program].into_iter().chain(&command.argv).eq(destination.words.iter());
        // One that opens no folder needs this process to run it.
        let is_kept = destination.writes.is_empty() && !taken.any(is_it);
        Self { before: programs_in(&destination.programs), destination, is_kept }
    }

    /// What came of it, now that its command has ended. `variables` are those the shells have.
    pub fn landed(self, variables: &Variables) -> Landed {
        let Self { destination, before, is_kept } = self;
        let folder = &destination.programs;
        // One that was there already is no news, but the answer all the same.
        let is_asked = |name: &OsString| destination.packages.iter().any(|package| program_of(package) == *name);
        let there = programs_in(folder).into_iter();
        let now = there.filter(|(name, file)| before.get(name) != Some(file) || is_asked(name));
        let names = now.filter_map(|(name, _)| name.into_string().ok()).filter(|name| !name.starts_with('.'));
        let own = canonical_path(folder).ok();
        let programs = names.map(|name| {
            let called = match first_executable(&name, folder, variables) {
                Some(found) if found.parent().and_then(|at| canonical_path(at).ok()) == own => Called::ByItsName,
                Some(other) => Called::AnotherOne(other),
                None => Called::ByItsPath,
            };
            (name, called)
        });
        let programs: Vec<_> = programs.collect();
        Landed { is_kept: is_kept && programs.is_empty(), programs, destination }
    }
}

/// What the program of `package` is most often called: its name without where it comes from and its version.
fn program_of(package: &str) -> &str {
    let name = package.rsplit('/').next().unwrap_or(package);
    name.split('@').next().unwrap_or(name)
}

/// What came of an installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Landed {
    pub destination: Destination,
    /// The programs that were put there, and how a shell calls each.
    pub programs: Vec<(String, Called)>,
    /// Nothing came of it because it stayed in the fence: only this process could have run it, and the command does
    /// not let it. Something stands in front of or around it that this process does not follow.
    pub is_kept: bool,
}

/// How a shell of the user calls a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Called {
    ByItsName,
    /// Its folder is none of those the shell looks in.
    ByItsPath,
    /// Its name calls another program, which this is.
    AnotherOne(PathBuf),
}
