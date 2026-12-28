//! Whose hand may be in what runs outside of the fence. A program is more than its file: every link on the way to it,
//! what its first line names, what it starts by a name and what its words name count like the file itself.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::Variables;
use super::homebrew::first_executable;
use super::installer::{interpreter_line, is_the_systems};
use super::installs::global_install;
use super::managers::Manager;
use crate::fence::{led_through, real_path};
use crate::fs_identity::canonical_path;

/// Says whether something in a fence may have had a hand in what is at a real path.
type IsOpen<'a> = &'a dyn Fn(&Path) -> bool;

/// Whether something in a fence may have had a hand in what is at `path`, or in a link that leads there. An application
/// is one with everything in its folder. What the system alone may change is nobody's in there.
pub(super) fn is_anybodys(path: &Path, is_open: IsOpen<'_>) -> bool {
    let Some(led) = path.to_str().filter(|path| real_path(path).is_some()).map(led_through) else { return true };
    let is_application = |part: &&Path| part.extension().is_some_and(|name| name == "app");
    let is_changed =
        |at: &Path| !is_the_systems(at) && is_open(at.ancestors().filter(is_application).last().unwrap_or(at));
    led.iter().any(|at| is_changed(Path::new(at)))
}

/// The same for all that runs when a program is started with `words` in `cwd`: the first of them is its path, and it
/// finds others by `variables`. What nobody can read may be anybody's.
pub(super) fn is_run_by_anybody(
    mut words: Vec<String>,
    cwd: &Path,
    variables: &Variables,
    is_open: IsOpen<'_>,
) -> bool {
    /// As many scripts run by a script.
    const SCRIPTS: usize = 4;
    /// Told code instead of a file, these look for what it needs where they start and in the home of the user.
    const LOOK_AROUND: [&str; 2] = ["python", "node"];
    for script in 0..SCRIPTS {
        let Some((first, mut given)) = words.split_first() else { return true };
        let mut program = cwd.join(first);
        if program.ends_with("env") {
            given = given.strip_prefix(&["-S".to_owned()]).unwrap_or(given);
            let Some((name, its)) = given.split_first().filter(|_| !is_anybodys(&program, is_open)) else {
                return true;
            };
            let is_plain = !name.starts_with('-') && !name.contains('=');
            let Some(named) = first_executable(name, cwd, variables).filter(|_| is_plain) else { return true };
            (program, given) = (named, its);
        }
        let name = program.file_name().and_then(OsStr::to_str).unwrap_or_default();
        let is_told_code = || given.first().is_some_and(|word| word.starts_with('-'));
        // One that installs nothing with it runs what it finds where it starts, or among what it keeps.
        let runs_a_package = || {
            let words: Vec<_> = [name].into_iter().chain(given.iter().map(String::as_str)).collect();
            Manager::called(name).is_some() && global_install(&words).is_none()
        };
        let looks_around = || LOOK_AROUND.iter().any(|own| name.starts_with(own)) && is_told_code() || runs_a_package();
        if is_anybodys(&program, is_open) || script == 0 && looks_around() {
            return true;
        }
        match canonical_path(&program).ok().and_then(|real| interpreter_line(&real)) {
            None => return true,
            Some(None) => return false,
            Some(Some(line)) => words = line,
        }
    }
    true
}

/// `path` with those of its folders first in which nothing in a fence can ever have put a program. Each keeps its place
/// among its own, and none is left out. `None` when it cannot be written.
pub(super) fn with_the_kept_first(path: &OsStr, is_open: IsOpen<'_>) -> Option<String> {
    let is_kept = |folder: &PathBuf| folder.is_absolute() && !is_anybodys(folder, is_open);
    let (kept, open): (Vec<_>, Vec<_>) = std::env::split_paths(path).partition(is_kept);
    std::env::join_paths(kept.into_iter().chain(open)).ok()?.into_string().ok()
}

/// What comes before a path that is written like an address.
const FILE: &str = "file:";

/// Whether `word` names something by an address elsewhere.
pub(super) fn is_address(word: &str) -> bool {
    word.contains("://") && !word.contains(FILE)
}

/// The paths of this computer that `word` of a command names which runs in `cwd`, with an option or another word before
/// each. A name alone may be that of something else: it counts where `counts` says so and something is called that there.
pub(super) fn named_by(word: &str, cwd: &Path, counts: bool) -> Vec<PathBuf> {
    /// By how a word ends a package manager takes it for a file.
    const PACKED: [&str; 8] = [".whl", ".zip", ".tar", ".gz", ".tgz", ".gem", ".bz2", ".xz"];
    if is_address(word) {
        return Vec::new();
    }
    let parts = [word].into_iter().chain(word.split([' ', '=', ',', '@']));
    let parts = parts.filter_map(|part| part.rsplit(FILE).next()).filter(|part| !part.is_empty());
    let named = parts.filter(|part| {
        let is_path = part.starts_with(['.', '/']) || PACKED.iter().any(|end| part.ends_with(end));
        is_path || (counts || part.contains('/')) && cwd.join(part).exists()
    });
    let mut named: Vec<_> = named.map(PathBuf::from).collect();
    named.dedup();
    named
}
