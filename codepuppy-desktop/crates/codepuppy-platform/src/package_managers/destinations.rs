//! Where an installation puts its programs. The manager says so itself, before the user is asked: the card names the
//! folder, that folder is opened for this one command, and there somebody looks afterwards whether a program came.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use codepuppy_permissions::free_writes::OpenPlace;
use codepuppy_permissions::installs::DeclaredAddon;

use super::addons::{folders_of, named_in};
use super::command::{singles, word_at_home};
use super::homebrew::{first_executable, installation_of};
use super::installer::interpreter_line;
use super::installs::{
    assigned_name, global_change, global_install, goes_on_in, last_part, parted, program_index, runs_as_written,
};
use super::managers::{Installs, Manager, NOWHERE, PUTS_ON_THE_PATH, Runner, Told, VOLTA, is_understood, within};
use super::origins::{is_address, named_by};
use super::{EnginePackageManagers, PlannedCommand, PlannedKind, Variables};
use crate::fence::{SANDBOX_EXEC, led_through, real_path};
use crate::fs_identity::{canonical_path, identity_of};
use crate::process::ProcessSpec;
use crate::subprocess::{ToolRun, printed_by, run};

/// How long the user waits for the manager to say where it installs, before the card comes without that. An npm that
/// has not run for a while takes seconds to start, and its installation would then begin as slowly.
const ANSWER: Duration = Duration::from_secs(20);
const ANSWER_BYTES: usize = 16 * 1024;

/// Where one installation of a command goes, or a change of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub work: Work,
    /// The name of the manager, or of the program that installs an add-on.
    pub manager: String,
    /// The program and its arguments, as the user agreed to them.
    pub words: Vec<String>,
    /// What it is asked to install or to change, as the command names it.
    pub packages: Vec<String>,
    /// The folders it goes to, none of which lies in another. Nothing is opened for it that lies in none of them.
    pub folders: Vec<PathBuf>,
    /// Where the programs are found.
    pub programs: Vec<PathBuf>,
    /// What a manager that runs in the fence writes there. Nothing for brew, which no shell runs itself.
    pub writes: Vec<OpenPlace>,
    /// What only some packages bring there.
    pub also: Vec<OpenPlace>,
    /// Whether the user may write there at all.
    pub is_theirs: bool,
    /// Whether this process runs it, outside of the fence, unless something in its command keeps it in there.
    pub leaves: bool,
    /// Where what it then starts or loads of what is there already lies, with every link on the way. `None` when nobody
    /// can tell.
    pub loads: Option<Vec<String>>,
}

/// What a command does to the programs of the whole computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Installs,
    /// It updates or removes what is installed.
    Changes,
    /// It adds something to an application, which an extension brings.
    AddsOn,
}

/// The words of `command`, when it is a single one and they mean what they say to a shell of the user whose home is
/// `home`.
fn words_of(command: &str, home: &str) -> Option<Vec<String>> {
    let read = singles(command)?;
    let [single] = read.as_slice() else { return None };
    single.words.iter().map(|word| word_at_home(word.raw, home)).collect()
}

/// What a manager was asked, where and with which variables, and the folder it said.
type Said = Vec<((Vec<String>, PathBuf, Variables), Option<String>)>;

impl EnginePackageManagers {
    /// Where the installations and changes among `commands` go, each a single command of a shell that starts in `cwd`.
    /// `fence` makes the profile a manager is asked in; without one it is not asked. What nobody says it of is left
    /// out.
    pub fn of_commands(&self, commands: &[String], cwd: &Path, fence: impl Fn() -> Option<String>) -> Vec<Destination> {
        let Some(home) = self.home() else { return Vec::new() };
        let commands: Vec<_> = commands.iter().map(|command| words_of(command, &home)).collect();
        self.destinations(&commands, cwd, &fence)
    }

    /// The same for all of `text`, which a shell runs in `cwd`. `approved` are the words of the installations the user
    /// agreed to, some of which may stand where this process does not read them.
    pub fn of_a_shell(
        &self,
        text: &str,
        approved: &[Vec<String>],
        cwd: &Path,
        fence: impl Fn() -> Option<String>,
    ) -> Vec<Destination> {
        let Some(home) = self.home() else { return Vec::new() };
        let read = singles(text).unwrap_or_default();
        let words = read.iter().map(|single| single.words.iter().map(|word| word_at_home(word.raw, &home)).collect());
        let mut commands: Vec<Option<Vec<String>>> = words.collect();
        // What it is told in front of it is not among the words the user agreed to.
        let is_read = |words: &Vec<String>| {
            commands.iter().flatten().any(|read| read[program_index(read)..] == *words || read == words)
        };
        let elsewhere: Vec<_> = approved.iter().filter(|words| !is_read(words)).cloned().map(Some).collect();
        commands.extend(elsewhere);
        self.destinations(&commands, cwd, &fence)
    }

    /// Whether `to` is where its manager installs when nothing but the user's own settings tells it, and neither the
    /// command nor a file of the project it runs in.
    pub fn is_their_own(&self, to: &Destination, fence: impl Fn() -> Option<String>) -> bool {
        let words: Vec<&str> = to.words.iter().map(String::as_str).collect();
        let (Some(home), Some((program, args))) = (self.home(), to.words.split_first()) else { return false };
        let own: Vec<_> = [last_part(program)].into_iter().chain(words.iter().skip(1).copied()).collect();
        let Some((manager, own)) = global_install(&own).or_else(|| global_change(&own)) else { return false };
        // `python -m pip` says so again.
        let module = args.len().saturating_sub(own.len());
        let asker = Asker { manager, program, module: &words[1..=module], options: &[], cwd: Path::new(&home) };
        let variables = &self.0.setup.variables;
        asker.places(variables, &mut asked_once(&fence)).is_some_and(|places| places.named() == to.folders)
    }

    fn home(&self) -> Option<String> {
        self.0.setup.variables.get(&OsString::from("HOME"))?.to_str().map(str::to_owned)
    }

    /// The words of each of `commands`, as [`Self::of_addons`] takes them.
    pub fn words_of(&self, commands: &[String]) -> Vec<Option<Vec<String>>> {
        let home = self.home();
        commands.iter().map(|command| words_of(command, home.as_deref()?)).collect()
    }

    /// Those of `commands`, which a shell runs that starts in `cwd`, that install one of `declared`: each as this process
    /// would run it, `None` when nobody can tell in which folder, and what it writes in the fence. These are the folders of
    /// its application, those its words name and those of the manager that runs it, as far as each `may_open`. One of
    /// which nothing is known is left out.
    pub fn of_addons(
        &self,
        commands: &[Option<Vec<String>>],
        cwd: &Path,
        declared: &[DeclaredAddon],
        fence: impl Fn() -> Option<String>,
        may_open: impl Fn(&OpenPlace) -> bool,
    ) -> Vec<(Option<PlannedCommand>, Destination)> {
        let mut ask = asked_once(&fence);
        let (mut found, mut at) = (Vec::new(), Some(cwd.to_path_buf()));
        for words in commands {
            let addon = words.as_ref().and_then(|words| declared.iter().find(|addon| addon.command == *words));
            // What brew does is its own, whoever declares it.
            let addon = addon.filter(|addon| addon.command.first().is_some_and(|program| last_part(program) != "brew"));
            if let Some(to) = addon.and_then(|addon| self.addon(addon, cwd, &may_open, &mut ask)) {
                let planned = at.as_ref().and_then(|at| PlannedCommand::alone(PlannedKind::Addon, &to.words, at));
                found.push((planned, to));
            }
            at = at.and_then(|at| goes_on_in(&at, words.as_deref()));
        }
        found
    }

    fn addon(
        &self,
        addon: &DeclaredAddon,
        cwd: &Path,
        may_open: &dyn Fn(&OpenPlace) -> bool,
        ask: Ask<'_>,
    ) -> Option<Destination> {
        let words = addon.command.clone();
        let program = words.first()?;
        let name = last_part(program);
        let own: Vec<&str> = [name].into_iter().chain(words.iter().skip(1).map(String::as_str)).collect();
        // Where an installation goes is told with it. What the others keep for one run is open in every fence.
        let keeps = |manager: &&Manager| manager.runner == Runner::Host && global_install(&own).is_none();
        let kept = Manager::called(name).filter(keeps).and_then(|manager| {
            let asker = Asker { manager, program, module: &[], options: &[], cwd };
            asker.places(&self.0.setup.variables, ask).filter(|kept| kept.writes.iter().all(may_open))
        });
        // What only some packages bring is not opened for one that installs none, and not named either.
        let kept = Places { also: Vec::new(), ..kept.unwrap_or_default() };
        let (mut folders, mut writes) = (kept.named(), kept.writes);
        for folder in folders_of(addon, Path::new(&self.home()?)).into_iter().chain(named_in(&words)) {
            let place = OpenPlace::Folder(folder.to_str()?.to_owned());
            if !folders.iter().any(|known| folder.starts_with(known)) && may_open(&place) {
                folders.push(folder);
                writes.push(place);
            }
        }
        (!folders.is_empty()).then(|| Destination {
            work: Work::AddsOn,
            manager: name.to_owned(),
            words: words.clone(),
            packages: Vec::new(),
            folders,
            programs: Vec::new(),
            writes,
            also: Vec::new(),
            // Which of them it needs is known to it alone.
            is_theirs: true,
            leaves: true,
            loads: Some(Vec::new()),
        })
    }

    fn destinations(
        &self,
        commands: &[Option<Vec<String>>],
        cwd: &Path,
        fence: &dyn Fn() -> Option<String>,
    ) -> Vec<Destination> {
        let mut ask = asked_once(fence);
        let (mut found, mut at) = (Vec::new(), Some(cwd.to_path_buf()));
        for words in commands {
            found.extend(words.as_ref().and_then(|words| self.destination(words, cwd, at.as_deref(), &mut ask)));
            at = at.and_then(|at| goes_on_in(&at, words.as_deref()));
        }
        found
    }

    /// Where `words` goes, which a shell runs that was started in `cwd` and is `at` now, as long as that can be told.
    fn destination(&self, words: &[String], cwd: &Path, at: Option<&Path>, ask: Ask<'_>) -> Option<Destination> {
        let (in_front, words) = words.split_at(program_index(words));
        let program = words.first()?;
        let name = last_part(program);
        let own: Vec<&str> = [name].into_iter().chain(words.iter().skip(1).map(String::as_str)).collect();
        let (work, by, (manager, args)) = match global_install(&own) {
            Some(found) => (Work::Installs, found.0.installs, found),
            None => global_change(&own).and_then(|found| Some((Work::Changes, found.0.changes?, found)))?,
        };
        // Which Python one runs with is said by where it runs and by what ran before it.
        let cwd = if matches!(by, Installs::Without(..)) { at? } else { cwd };
        let (options, named) = parted(manager, args);
        if named.first() == Some(&PUTS_ON_THE_PATH) {
            return None;
        }
        let packages: Vec<_> = named.iter().skip(by.verbs()).map(|name| (*name).to_owned()).collect();
        let mut leaves = work == Work::Installs && self.0.runs(manager, words, cwd);
        // What it is given to load. One that is told no package takes what lies where it starts.
        let given = match manager.loads {
            None => Some(Vec::new()),
            Some(_) if packages.is_empty() => None,
            Some(_) => {
                let words = beside_its_folder(manager, &options).into_iter();
                words
                    .chain(packages.iter().map(String::as_str))
                    .map(|word| loaded_for(word, at))
                    .collect::<Option<Vec<_>>>()
                    .and_then(|all| ways_to(&all.concat()))
            }
        };
        let mut variables = self.0.setup.variables.clone();
        let mut places = if manager.name() == "brew" {
            // Its folder is known. What stands in front of it says who runs it, not where it installs.
            let brew = installation_of(program, cwd, &variables, &self.0.setup.installations)?;
            let (folders, programs) = (vec![brew.prefix().to_path_buf()], vec![brew.programs()]);
            Places { folders, programs, loads: Some(Vec::new()), ..Places::default() }
        } else {
            if !runs_as_written(in_front) {
                return None;
            }
            for given in in_front.iter().filter(|word| assigned_name(word).is_some()) {
                let (name, value) = given.split_once('=')?;
                if !is_understood(name) {
                    return None;
                }
                variables.insert(name.into(), value.into());
                // With one of its own it runs in the fence.
                leaves = false;
            }
            if leaves && given.is_some() {
                // It runs with the folders of the user then, and may go by them: the engine has others.
                for name in ["XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"].map(OsString::from) {
                    match self.0.setup.own_variables.get(&name) {
                        Some(own) => variables.insert(name, own.clone()),
                        None => variables.remove(&name),
                    };
                }
            }
            // It is started before the user agreed to anything, so it has to be the manager they have, or one that nobody
            // in a fence could have put there.
            let is_theirs = || first_executable(name, cwd, &variables).as_deref() == Some(Path::new(program));
            if program.contains('/') && !leaves && !is_theirs() {
                return None;
            }
            let module = own.get(1..own.len() - args.len())?;
            Asker { manager, program, module, options: &options, cwd }.places(&variables, ask)?
        };
        places.loads = places.loads.zip(given).map(|(own, given)| [own, given].concat());
        let folders = places.named();
        let Places { programs, writes, also, first, loads, .. } = places;
        // Without the first of what it writes in each it installs nothing, and the user finds it by the programs.
        let is_theirs = first.iter().chain(&programs).all(|place| may_write(place));
        let (manager, words) = (manager.name().to_owned(), words.to_vec());
        Some(Destination { work, manager, words, packages, folders, programs, writes, also, is_theirs, leaves, loads })
    }
}

/// The words of `options` without a whole path that says the first of the folders `manager` installs into: what is loaded
/// of that is told with the folder.
fn beside_its_folder<'a>(manager: &Manager, options: &[&'a str]) -> Vec<&'a str> {
    let told = manager.targets.first().map_or(&[][..], |target| target.told);
    let says_it = |option: &str| told.iter().any(|told| matches!(told, Told::Option(name, _) if *name == option));
    let before = std::iter::once(&"").chain(options);
    let is_it = |(before, word): &(&&str, &&str)| {
        let (option, folder) = word.split_once('=').unwrap_or((before, word));
        says_it(option) && folder.starts_with('/')
    };
    before.zip(options).filter(|word| !is_it(word)).map(|(_, word)| *word).collect()
}

/// What an installation loads of this computer for `word` of its command, which a shell runs `at` a folder: what it names
/// by a whole path. `None` where that may be anything, as it counts from that folder or is for another to read.
fn loaded_for(word: &str, at: Option<&Path>) -> Option<Vec<String>> {
    /// What follows these is handed on to another, or is where it installs too, and may count from that folder.
    const HANDED_ON: [&str; 4] = ["--pip-args", "--bindir", "-n", "--build-root"];
    if HANDED_ON.contains(&word.split('=').next().unwrap_or(word)) {
        return None;
    }
    let at = at?;
    let named = named_by(word, at, true);
    // It is made there first, or is a gem that goes before the one of that name elsewhere.
    let is_made = named.is_empty() && word.contains('/') && !is_address(word);
    let name = word.split(':').next().unwrap_or(word);
    let is_its_gem = |file: std::fs::DirEntry| {
        file.file_name().to_str().is_some_and(|file| file.starts_with(name) && file.ends_with(".gem"))
    };
    let lies_there = || std::fs::read_dir(at).into_iter().flatten().flatten().any(is_its_gem);
    let is_there = is_made || named.iter().any(|path| path.is_relative()) || lies_there();
    let named = named.into_iter().map(|path| path.to_str().map(str::to_owned));
    if is_there { None } else { named.collect() }
}

/// Every way to each of `all`, `None` when nobody can tell one.
fn ways_to(all: &[String]) -> Option<Vec<String>> {
    let ways = all.iter().map(|place| real_path(place).map(|_| led_through(place)));
    Some(ways.collect::<Option<Vec<_>>>()?.concat())
}

impl Destination {
    /// Whether `command` is the one it is of. An add-on is started by the path its name led to.
    pub fn is_of(&self, command: &PlannedCommand) -> bool {
        let PlannedCommand { kind, program, argv, .. } = command;
        let is_called = |name: &String| name == program || *kind == PlannedKind::Addon && last_part(program) == name;
        self.words.split_first().is_some_and(|(name, args)| is_called(name) && args == argv)
    }
}

/// Says the folder a manager prints for a question it is asked with some variables in a folder.
type Ask<'a> = &'a mut dyn FnMut(Vec<String>, &Path, &Variables) -> Option<String>;

/// Asks in `fence`, and each question once.
fn asked_once(fence: &dyn Fn() -> Option<String>) -> impl FnMut(Vec<String>, &Path, &Variables) -> Option<String> + '_ {
    let mut known = Said::new();
    move |question, cwd, variables| {
        let asked = (question, cwd.to_path_buf(), variables.clone());
        if let Some((_, folder)) = known.iter().find(|(before, _)| *before == asked) {
            return folder.clone();
        }
        let folder = fence().and_then(|fence| says(&asked.0, cwd, variables, &fence));
        known.push((asked, folder.clone()));
        folder
    }
}

/// The folders of one installation, and what of them it writes.
#[derive(Default)]
struct Places {
    /// Those in which it writes something whatever it installs.
    folders: Vec<PathBuf>,
    programs: Vec<PathBuf>,
    writes: Vec<OpenPlace>,
    also: Vec<OpenPlace>,
    /// The first of what it writes in each folder.
    first: Vec<PathBuf>,
    /// As in [`Destination::loads`].
    loads: Option<Vec<String>>,
}

impl Places {
    /// The folders a card names: those it writes in, and what only some packages bring that lies in none of them.
    fn named(&self) -> Vec<PathBuf> {
        let also = self.also.iter().map(|place| PathBuf::from(place.path()));
        let all: Vec<_> = self.folders.iter().cloned().chain(also).collect();
        let is_in_another = |folder: &PathBuf| all.iter().any(|other| other != folder && folder.starts_with(other));
        let mut named: Vec<PathBuf> = Vec::new();
        for folder in all.iter().filter(|folder| !is_in_another(folder)) {
            if !named.contains(folder) {
                named.push(folder.clone());
            }
        }
        named
    }
}

/// One manager as a command names it, which is asked where it installs.
struct Asker<'a> {
    manager: &'static Manager,
    program: &'a str,
    /// What stands between the program and what it is told: `-m pip` for Python.
    module: &'a [&'a str],
    options: &'a [&'a str],
    cwd: &'a Path,
}

impl Asker<'_> {
    /// `None` when nobody says one of its folders.
    fn places(&self, variables: &Variables, ask: Ask<'_>) -> Option<Places> {
        let program = first_executable(self.program, self.cwd, variables)?;
        let leads_to = canonical_path(&program).ok()?;
        let mut targets = match leads_to.file_name() {
            Some(name) if name == "volta-shim" => &VOLTA[..],
            _ => self.manager.targets,
        };
        if !self.manager.otherwise.is_empty() {
            let mut says = targets.iter().flat_map(|target| target.told);
            match says.find_map(|told| self.told(*told, &program, variables, ask)) {
                Some(folder) if folder == NOWHERE => return None,
                Some(folder) if may_write(Path::new(&folder)) => {}
                _ => targets = self.manager.otherwise,
            }
        }
        let mut first = None;
        let mut places = Places::default();
        for target in targets {
            let folder = target.told.iter().find_map(|told| self.told(*told, &program, variables, ask))?;
            first.get_or_insert_with(|| folder.clone());
            let holds: Vec<_> = target.holds.iter().map(|held| held.of(&folder)).collect();
            places.first.extend(holds.first().map(|place| PathBuf::from(place.path())));
            places.writes.extend(holds);
            places.also.extend(target.also.iter().map(|held| held.of(&folder)));
            places.programs.extend(target.programs.iter().map(|name| PathBuf::from(within(&folder, name))));
            if !target.holds.is_empty() {
                places.folders.push(PathBuf::from(folder));
            }
        }
        places.loads = match self.manager.loads {
            Some((names, told)) => {
                let own = first.iter().flat_map(|folder| names.split(' ').map(|name| within(folder, name))).collect();
                self.loads(own, told, &program, variables, ask)
            }
            None => Some(Vec::new()),
        };
        // A version manager writes programs of its own for what was installed, and only those are found.
        if let Some(shims) = shims_of(&program, &leads_to) {
            places.writes.push(OpenPlace::Folder(shims.to_str()?.to_owned()));
            places.folders.push(shims.to_path_buf());
        }
        (!places.folders.is_empty()).then_some(places)
    }

    /// Every way to what an installation loads: to each of `all`, and to the folders that `told` names beside them. `None`
    /// when nobody can tell one.
    fn loads(
        &self,
        mut all: Vec<String>,
        told: &[Told],
        program: &Path,
        variables: &Variables,
        ask: Ask<'_>,
    ) -> Option<Vec<String>> {
        for told in told {
            match told {
                // It names all of its folders.
                Told::Itself(question, _) => {
                    all.extend(self.asks(question, variables, ask)?.split(':').map(str::to_owned));
                }
                told => all.extend(self.told(*told, program, variables, ask)),
            }
        }
        ways_to(&all)
    }

    /// What the manager says when it is asked `question`.
    fn asks(&self, question: &[&str], variables: &Variables, ask: Ask<'_>) -> Option<String> {
        let options = if self.manager.hears_options { self.options } else { &[] };
        let asked = [self.program].into_iter().chain(self.module.iter().copied());
        let asked = asked.chain(question.iter().copied()).chain(options.iter().copied());
        ask(asked.map(str::to_owned).collect(), self.cwd, variables)
    }

    /// The folder `told` tells, an absolute one.
    fn told(&self, told: Told, program: &Path, variables: &Variables, ask: Ask<'_>) -> Option<String> {
        let home = variables.get(&OsString::from("HOME"))?.to_str()?;
        let absolute = |folder: &String| Path::new(folder).is_absolute();
        // One names all of its folders, the one it installs into first.
        let mut itself =
            |question: &[&str], name: &str| Some(within(self.asks(question, variables, ask)?.split(':').next()?, name));
        let folder = match told {
            Told::Option(name, folder) => {
                let joined = |option: &&str| option.strip_prefix(name)?.strip_prefix('=').map(str::to_owned);
                let apart = || {
                    let at = self.options.iter().position(|option| *option == name)?;
                    self.options.get(at + 1).map(|value| (*value).to_owned())
                };
                let value = self.options.iter().find_map(joined).or_else(apart)?;
                within(self.cwd.join(value).to_str()?, folder)
            }
            Told::Variable(name, folder) => within(variables.get(&OsString::from(name))?.to_str()?, folder),
            Told::Itself(question, folder) => itself(question, folder)?,
            Told::With(option, question, folder) => {
                self.options.contains(&option).then(|| itself(question, folder)).flatten()?
            }
            Told::ItsPython(question) => {
                let python = python_of(program)?;
                let asked = [python.to_str()?].into_iter().chain(question.iter().copied());
                ask(asked.map(str::to_owned).collect(), self.cwd, variables)?
            }
            Told::Usual(name) if name.starts_with('/') => name.to_owned(),
            Told::Usual(name) => within(home, name),
        };
        Some(folder).filter(absolute)
    }
}

/// The folder in which a version manager keeps scripts by the names of the programs it installed, when `program`, which
/// leads to `leads_to`, is one of them. One that keeps links to itself there writes none after an installation.
fn shims_of<'a>(program: &'a Path, leads_to: &Path) -> Option<&'a Path> {
    let folder = program.parent().filter(|folder| folder.file_name().is_some_and(|name| name == SHIMS))?;
    (leads_to.file_name() == program.file_name()).then_some(folder)
}

/// What version managers call the folder of the programs they write.
const SHIMS: &str = "shims";

/// The Python `program` runs with: itself, what its first line names, or what lies beside it.
fn python_of(program: &Path) -> Option<PathBuf> {
    if program.file_name()?.to_str()?.starts_with("python") {
        return Some(program.to_path_buf());
    }
    let named = interpreter_line(&canonical_path(program).ok()?)?;
    let named = named.and_then(|line| line.into_iter().next()).map(PathBuf::from);
    let beside = || program.with_file_name("python3");
    Some(named.filter(|path| path.is_absolute() && !path.ends_with("env")).unwrap_or_else(beside))
}

/// The folder a manager says when it is asked with `question` in `cwd` and in `fence`: what it prints last.
fn says(question: &[String], cwd: &Path, variables: &Variables, fence: &str) -> Option<String> {
    let (program, args) = question.split_first()?;
    let program = first_executable(program, cwd, variables)?;
    if opens_a_dialog(&program) {
        return None;
    }
    let spec = ProcessSpec::new(SANDBOX_EXEC, cwd).arg("-p").arg(fence).arg(program);
    let spec = args.iter().fold(spec, |spec, arg| spec.arg(arg));
    let spec = variables.iter().fold(spec, |spec, (name, value)| spec.env(name, value));
    let printed = printed_by(&spec, ANSWER, ANSWER_BYTES, &|| true).ok()?;
    let printed = String::from_utf8(printed).ok()?;
    let folder = printed.trim_end().lines().next_back()?.trim_end();
    Path::new(folder).is_absolute().then(|| folder.to_owned())
}

/// Whether all `program` does is to offer the user Apple's developer tools: without them the Python of the system is a
/// program that opens a dialog, and nobody asked for one yet.
fn opens_a_dialog(program: &Path) -> bool {
    let is_python =
        |name: &OsStr| name.to_str().is_some_and(|name| name.starts_with("python") || name.starts_with("pip"));
    let is_of_the_system =
        program.parent() == Some(Path::new("/usr/bin")) && program.file_name().is_some_and(is_python);
    is_of_the_system && !has_developer_tools()
}

/// Whether Apple's developer tools are on this computer, which nobody is asked for by looking.
fn has_developer_tools() -> bool {
    let tool = ToolRun {
        program: Path::new("/usr/bin/xcode-select"),
        args: vec!["-p".into()],
        stdin: Vec::new(),
        timeout: Duration::from_secs(1),
        stdout_cap: 1024,
    };
    run(tool).is_ok_and(|asked| asked.status.success())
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

/// Those in `folder`, none where it is not there.
fn programs_in(folder: &Path) -> io::Result<Programs> {
    let is_gone = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    let there = match std::fs::read_dir(folder) {
        Err(error) if is_gone(&error) => return Ok(Programs::new()),
        there => there?,
    };
    let programs = there.map(|program| {
        let program = program?;
        let file = program.metadata()?;
        Ok((program.file_name(), (identity_of(&program.path(), &file).ok(), file.modified().ok())))
    });
    // One that went away meanwhile is none of them.
    programs.filter(|program| !program.as_ref().is_err_and(is_gone)).collect()
}

/// An installation that runs, and what lay where it goes.
pub(super) struct Awaited {
    destination: Destination,
    /// By its folders of programs, `None` for one nobody could look into.
    before: Vec<Option<Programs>>,
    is_kept: bool,
}

impl Awaited {
    /// `taken` are the commands this process runs for the same shell.
    pub fn begin<'a>(destination: Destination, mut taken: impl Iterator<Item = &'a PlannedCommand>) -> Self {
        // One that opens no folder needs this process to run it.
        let is_kept = destination.writes.is_empty() && !taken.any(|command| destination.is_of(command));
        let before = destination.programs.iter().map(|folder| programs_in(folder).ok()).collect();
        Self { before, destination, is_kept }
    }

    /// What came of it, now that its command has ended. `variables` are those the shells have. `None` for one that
    /// brings no programs, and where nobody can tell.
    pub fn landed(self, variables: &Variables) -> Option<Landed> {
        let Self { destination, before, is_kept } = self;
        if destination.work == Work::Changes {
            return None;
        }
        // One that was there already is no news, but the answer all the same.
        let is_asked = |name: &OsString| destination.packages.iter().any(|package| program_of(package) == *name);
        // `None` where nobody can tell.
        let new_in = |(folder, before): (&PathBuf, &Option<Programs>)| {
            let there = programs_in(folder).ok()?.into_iter();
            let now = there.filter(|(name, file)| {
                before.as_ref().is_some_and(|before| before.get(name) != Some(file)) || is_asked(name)
            });
            let names = now.filter_map(|(name, _)| name.into_string().ok()).filter(|name| !name.starts_with('.'));
            // An installation that failed may leave a link behind that leads nowhere.
            let names = names.filter(|name| first_executable(&format!("./{name}"), folder, variables).is_some());
            let names: Vec<_> = names.collect();
            (before.is_some() || !names.is_empty()).then_some(names)
        };
        let looked: Vec<_> = destination.programs.iter().zip(&before).map(|of| (of.0, new_in(of))).collect();
        let news = looked.iter().find(|(_, names)| names.as_ref().is_some_and(|names| !names.is_empty()));
        let is_told = looked.iter().all(|(_, names)| names.is_some());
        let (folder, names) = news.or_else(|| looked.first().filter(|_| is_told))?;
        let own = canonical_path(folder).ok();
        // A version manager calls it for the shell by a program of its own, which has the same name.
        let is_a_shim = |at: &Path| at.file_name().is_some_and(|name| name == SHIMS);
        let programs = names.iter().flatten().map(|name| {
            let called = match first_executable(name, folder, variables) {
                Some(found) if found.parent().is_some_and(|at| is_a_shim(at) || canonical_path(at).ok() == own) => {
                    Called::ByItsName
                }
                Some(other) => Called::AnotherOne(other),
                None => Called::ByItsPath,
            };
            (name.clone(), called)
        });
        let programs: Vec<_> = programs.collect();
        let folder = (*folder).clone();
        Some(Landed { is_kept: is_kept && programs.is_empty(), folder, programs, destination })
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
    /// Where its programs are.
    pub folder: PathBuf,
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
