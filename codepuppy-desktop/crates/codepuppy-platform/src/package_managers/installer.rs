//! An installer other than brew that runs an installation the user approved outside the fence
//! (`package-installer.ts`): bound to what it is, not to the folder it is found in, and started so that it loads
//! nothing a fence can write.
//!
//! Those whose places a fence leaves open (npm, pip and their kind) install in there and never come here: what they
//! load outside of it would be anybody's.

use std::ffi::OsString;
use std::fs::{File, symlink_metadata};
use std::io::Read;
use std::path::{Path, PathBuf};

use super::homebrew::{HomebrewInstallation, first_executable};
use super::managers::{Manager, Runner};
use super::{Launch, Variables};
use crate::fs_identity::canonical_path;

/// Whether `formula` is the Homebrew formula `manager` comes in. The one of MacPorts comes in none.
fn own_formula(manager: &str, formula: &str) -> bool {
    match manager {
        "pipx" | "mas" => formula == manager,
        "gem" => match formula.strip_prefix("ruby") {
            Some(version) => {
                let digits = |version: &str| version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
                version.is_empty() || version.strip_prefix('@').is_some_and(|own| !own.is_empty() && digits(own))
            }
            None => false,
        },
        _ => false,
    }
}

/// How `program argv` is started outside the fence; `None` for an installer that is not protected as brew is.
pub(super) fn installer(
    program: &str,
    argv: &[String],
    cwd: &Path,
    variables: &Variables,
    installations: &[HomebrewInstallation],
) -> Option<Launch> {
    let manager = Path::new(program).file_name()?.to_str()?;
    // The table knows brew by another way.
    if manager == "brew" || Manager::called(manager)?.runner != Runner::Host {
        return None;
    }
    let kegs: Vec<_> = installations.iter().flat_map(HomebrewInstallation::kept_kegs).collect();
    let is_protected = |real: &Path| kegs.iter().any(|keg| real.starts_with(keg)) || nobody_writes(real);
    let found = first_executable(program, cwd, variables)?;
    let target = canonical_path(&found).ok().filter(|target| target.is_file())?;
    let in_own_keg = installations.iter().filter_map(HomebrewInstallation::cellar).any(|cellar| {
        let formula = target.strip_prefix(cellar).ok().and_then(|inside| inside.iter().next()?.to_str());
        kegs.iter().any(|keg| keg == cellar) && formula.is_some_and(|formula| own_formula(manager, formula))
    });
    let is_system = || found.parent().is_some_and(is_system_folder) && nobody_writes(&target);
    if target.file_name() != found.file_name() || !(in_own_keg || is_system()) {
        return None;
    }
    let mut args: Vec<OsString> = argv.iter().map(OsString::from).collect();
    let executable = match interpreter_line(&target)? {
        None => target,
        Some(line) => {
            let (path, given) = line.split_first()?;
            let path = Path::new(path);
            let is_named = path.is_absolute() && !path.ends_with("env") && given.len() <= 1;
            let interpreter = is_named.then(|| protected_hop(path, is_protected)).flatten()?;
            if interpreter_line(&interpreter)?.is_some() {
                return None;
            }
            args.splice(0..0, given.iter().map(OsString::from).chain([target.into_os_string()]));
            interpreter
        }
    };
    let mut variables = variables.clone();
    let path = variables.get(&OsString::from("PATH")).cloned().unwrap_or_default();
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in std::env::split_paths(&path) {
        let protected = folder.is_absolute() && canonical_path(&folder).is_ok_and(|real| is_protected(&real));
        if protected && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    variables.insert("PATH".into(), std::env::join_paths(folders).ok()?);
    // What Python reads besides, and a fence leaves open.
    variables.insert("PIP_CONFIG_FILE".into(), "/dev/null".into());
    variables.insert("PYTHONNOUSERSITE".into(), "1".into());
    Some(Launch { executable, args, variables })
}

/// Whether the user can change nothing on the way to `folder`: each part of it as it is written is the system's, and
/// so is where it leads.
fn is_system_folder(folder: &Path) -> bool {
    is_the_systems(folder) && canonical_path(folder).is_ok_and(|real| nobody_writes(&real))
}

/// Whether each part of `path` as it is written is the system's. Where a link in it leads is another matter.
pub(super) fn is_the_systems(path: &Path) -> bool {
    let of_the_system = |part: &Path| {
        let meta = symlink_metadata(part);
        meta.is_ok_and(|meta| is_roots(&meta, !meta.is_symlink()))
    };
    path.is_absolute() && path.ancestors().all(of_the_system)
}

/// Whether `real` and every folder above it are the system's.
fn nobody_writes(real: &Path) -> bool {
    real.ancestors().all(|part| part.metadata().is_ok_and(|meta| is_roots(&meta, true)))
}

#[cfg(unix)]
fn is_roots(meta: &std::fs::Metadata, look_at_mode: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.uid() == 0 && (!look_at_mode || meta.mode() & 0o022 == 0)
}

#[cfg(not(unix))]
fn is_roots(_meta: &std::fs::Metadata, _look_at_mode: bool) -> bool {
    false
}

/// The path a protected interpreter is started by: from the first link after which every one lies in a protected
/// folder, so that the Python of an environment of its own still finds that. `None` when it leads to a program that is
/// not protected.
fn protected_hop(path: &Path, is_protected: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    const LONGEST: usize = 32;
    let folder_of = |hop: &Path| canonical_path(hop.parent()?).ok();
    let mut hops = vec![path.to_path_buf()];
    while let Some(last) = hops.last().filter(|last| last.is_symlink()) {
        if hops.len() > LONGEST {
            return None;
        }
        let next = folder_of(last)?.join(std::fs::read_link(last).ok()?);
        hops.push(next);
    }
    let real = canonical_path(hops.last()?).ok()?;
    if !is_protected(&real) || !real.is_file() {
        return None;
    }
    let mut from = hops.pop()?;
    while let Some(before) = hops.pop() {
        if !is_protected(&folder_of(&before)?) {
            break;
        }
        from = before;
    }
    Some(folder_of(&from)?.join(from.file_name()?))
}

/// The words of the `#!` line of a script, `Some(None)` for a program that is none.
pub(super) fn interpreter_line(file: &Path) -> Option<Option<Vec<String>>> {
    const LONGEST: u64 = 256;
    let mut head = Vec::new();
    File::open(file).ok()?.take(LONGEST).read_to_end(&mut head).ok()?;
    let Some(line) = head.strip_prefix(b"#!") else { return Some(None) };
    let line = line.split(|byte| *byte == b'\n').next().unwrap_or_default();
    Some(Some(String::from_utf8_lossy(line).split_ascii_whitespace().map(str::to_owned).collect()))
}
