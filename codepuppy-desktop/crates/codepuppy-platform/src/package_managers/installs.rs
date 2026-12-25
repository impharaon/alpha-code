//! Which single command installs a program for the whole computer, and what the user has to have agreed to before it
//! runs outside the fence (`software-install-command.ts`; what brew may do is in `package-manager-plan.ts`).

use std::path::{Path, PathBuf};

use super::PlannedKind;
use super::managers::{Installs, Manager, told_to_brew};

/// The manager `words` install a program with for the whole computer, and what they say to it beside its name: `pip`
/// also for `python -m pip`. `None` when they do something else (`globalInstallManager`).
pub(super) fn global_install<'a, 'w>(words: &'a [&'w str]) -> Option<(&'static Manager, &'a [&'w str])> {
    works_globally(words, |manager| Some(manager.installs))
}

/// The same for what they change or remove of what the manager installed so.
pub(super) fn global_change<'a, 'w>(words: &'a [&'w str]) -> Option<(&'static Manager, &'a [&'w str])> {
    works_globally(words, |manager| manager.changes)
}

fn works_globally<'a, 'w>(
    words: &'a [&'w str],
    by: impl Fn(&Manager) -> Option<Installs>,
) -> Option<(&'static Manager, &'a [&'w str])> {
    let (name, args) = match words {
        ["python" | "python3", "-m", module, args @ ..] if *module == "pip" => (module, args),
        [name, args @ ..] => (name, args),
        [] => return None,
    };
    let works = |manager: &&Manager| {
        let (_, own) = parted(manager, args);
        let verb = own.first().copied().unwrap_or_default();
        by(manager).is_some_and(|by| match by {
            Installs::By(verbs) => verbs.contains(&verb),
            Installs::Globally(verbs) => verbs.contains(&verb) && is_global(manager, args),
            Installs::Within(group, commands) => verb == group && own.get(1).is_some_and(|own| commands.contains(own)),
            Installs::With(command, option) => verb == command && args.contains(&option),
            Installs::Without(command, options) => {
                let says = |arg: &&str| options.contains(&arg.split_once('=').map_or(*arg, |(option, _)| option));
                verb == command && !args.iter().any(says)
            }
        })
    };
    Manager::all_called(name).find(works).map(|manager| (manager, args))
}

/// The options among `args`, with the values of those that have one, and the words that are neither.
pub(super) fn parted<'w>(manager: &Manager, args: &[&'w str]) -> (Vec<&'w str>, Vec<&'w str>) {
    let (mut options, mut own) = (Vec::new(), Vec::new());
    let mut rest = args.iter().copied();
    while let Some(arg) = rest.next() {
        if arg == "--" {
            own.extend(rest);
            break;
        }
        if arg.starts_with('-') || (manager.name() == "cargo" && arg.starts_with('+')) {
            options.push(arg);
            if manager.valued.contains(&arg) {
                options.extend(rest.next());
            }
        } else {
            own.push(arg);
        }
    }
    (options, own)
}

/// Whether `manager` installs for the whole computer with `args`, as npm reads them: the last word on it counts.
fn is_global(manager: &Manager, args: &[&str]) -> bool {
    let mut global = false;
    let mut location = None;
    let mut rest = args.iter().copied();
    while let Some(arg) = rest.next() {
        let flags = arg.strip_prefix('-').filter(|flags| flags.contains('g'));
        match arg {
            "--" => break,
            "--global" | "--global=true" => global = true,
            "--no-global" | "--global=false" => global = false,
            _ if flags.is_some_and(|flags| flags.chars().all(|flag| manager.flags.contains(flag))) => global = true,
            "--location" | "-L" => location = rest.next(),
            _ => {
                if let Some(value) = arg.strip_prefix("--location=") {
                    location = Some(value);
                } else if manager.valued.contains(&arg) {
                    rest.next();
                }
            }
        }
    }
    global || location == Some("global")
}

/// The words that run the command after them (`PRECOMMANDS`). `sudo` and `nohup` change what it may do or how long
/// it lives, so they are not among [`NEUTRAL`].
const IN_FRONT: [&str; 12] =
    ["builtin", "command", "time", "coproc", "!", "noglob", "nocorrect", "exec", "-", "sudo", "env", "nohup"];
const NEUTRAL: [&str; 10] = ["builtin", "command", "time", "coproc", "!", "noglob", "nocorrect", "exec", "-", "env"];

pub(super) fn last_part(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// The name that `word` gives a value to, as `NAME=value` does.
pub(super) fn assigned_name(word: &str) -> Option<&str> {
    let (name, _) = word.split_once('=')?;
    let is_letter = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_';
    let is_name =
        name.bytes().next().is_some_and(is_letter) && name.bytes().all(|byte| is_letter(byte) || byte.is_ascii_digit());
    is_name.then_some(name)
}

/// Where a shell is, and finds the same programs, once it has run `words` in `at`: `None` when nobody can tell without
/// running them. `words` is `None` for a command that is not read.
pub(super) fn goes_on_in(at: &Path, words: Option<&[String]>) -> Option<PathBuf> {
    /// What changes which programs a shell finds, and by which version manager they are.
    const CHANGES: [&str; 23] = [
        ".",
        "source",
        "eval",
        "exec",
        "export",
        "unset",
        "set",
        "typeset",
        "declare",
        "alias",
        "unalias",
        "hash",
        "pushd",
        "popd",
        "conda",
        "mamba",
        "micromamba",
        "activate",
        "deactivate",
        "workon",
        "pyenv",
        "asdf",
        "mise",
    ];
    let words = words?;
    match (words.get(program_index(words)).map(|name| last_part(name))?, words) {
        ("cd", [_, to]) if !to.starts_with('-') => Some(at.join(to)),
        ("cd", _) => None,
        (name, _) => (!CHANGES.contains(&name)).then(|| at.to_path_buf()),
    }
}

/// Which of `words` is the program, after what is written in front of it (`programIndex`).
pub(super) fn program_index<S: AsRef<str>>(words: &[S]) -> usize {
    let word = |at: usize| words.get(at).map(AsRef::as_ref);
    let gives = |at: usize| word(at).is_some_and(|word| assigned_name(word).is_some());
    let mut at = 0;
    while gives(at) {
        at += 1;
    }
    while word(at).is_some_and(|word| IN_FRONT.contains(&last_part(word))) {
        at += 1;
        while gives(at) || word(at).is_some_and(|word| word.starts_with('-')) {
            at += 1;
        }
    }
    at
}

/// Whether what follows `in_front` runs as if it stood alone, but for the variables that are given a value there.
pub(super) fn runs_as_written(in_front: &[String]) -> bool {
    in_front.iter().all(|word| assigned_name(word).is_some() || NEUTRAL.contains(&word.as_str()))
}

/// Whether the user who agreed to `approved` agreed to `runs`, word for word (`approvesCommand`).
fn approves(approved: &[String], runs: &[&str]) -> bool {
    let (in_front, own) = approved.split_at(program_index(approved));
    let changes = |word: &String| {
        let word = last_part(word);
        IN_FRONT.contains(&word) && !NEUTRAL.contains(&word)
    };
    !in_front.iter().any(changes) && own == runs
}

/// Whether what was `approved` lets `runs`, a program and its arguments, leave the fence (`mayLeaveFence`): an
/// installation and the command of an extension need it word for word. What else brew does asks nobody.
pub(super) fn may_leave(kind: PlannedKind, runs: &[&str], approved: &[Vec<String>]) -> bool {
    let of_brew = || [&["brew"], runs.get(1..).unwrap_or_default()].concat();
    (kind == PlannedKind::Homebrew && global_install(&of_brew()).is_none())
        || approved.iter().any(|words| approves(words, runs))
}

/// Whether brew works on packages with `args`, and runs nothing else (`delegableBrew`).
///
/// brew moves a leading `-v` to the end, and takes the first word that asks for no help as its command.
pub(super) fn is_work_of_brew(args: &[&str]) -> bool {
    let (own, moved) = match args {
        ["-v", own @ ..] => (own, Some(&"-v")),
        own => (own, None),
    };
    let command = own.iter().chain(moved).find(|word| !["-h", "--help", "--usage", "-?", "help"].contains(word));
    command.is_none_or(|command| BREW_COMMANDS.contains(command))
}

const BREW_COMMANDS: &[&str] = &[
    "install",
    "instal",
    "reinstall",
    "upgrade",
    "uninstall",
    "uninstal",
    "rm",
    "remove",
    "update",
    "up",
    "update-reset",
    "cleanup",
    "autoremove",
    "link",
    "ln",
    "unlink",
    "pin",
    "unpin",
    "fetch",
    "tap",
    "untap",
    "tap-info",
    "postinstall",
    "post_install",
    "migrate",
    "missing",
    "doctor",
    "dr",
    "config",
    "--config",
    "info",
    "abv",
    "list",
    "ls",
    "search",
    "-S",
    "outdated",
    "deps",
    "uses",
    "leaves",
    "desc",
    "options",
    "formulae",
    "casks",
    "which-formula",
    "commands",
    "analytics",
    "shellenv",
    "--prefix",
    "--cellar",
    "--cache",
    "--caskroom",
    "--repository",
    "--repo",
    "--env",
    "environment",
    "--taps",
    "--version",
    "-v",
];

/// Whether a command may give brew a value for `name`: one that makes neither brew nor what it runs load anything
/// from elsewhere (`SAFE_ASSIGNMENTS`).
pub(super) fn may_be_given(name: &str) -> bool {
    ["PWD", "OLDPWD", "LANG"].contains(&name)
        || told_to_brew().contains(&name)
        || name.starts_with("LC_")
        || ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"].contains(&name.to_ascii_uppercase().as_str())
}
