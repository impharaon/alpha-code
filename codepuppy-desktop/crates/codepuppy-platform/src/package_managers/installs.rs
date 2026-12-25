//! Which single command installs a program for the whole computer, and what the user has to have agreed to before it
//! runs outside the fence (`software-install-command.ts`; what brew may do is in `package-manager-plan.ts`).

use super::PlannedKind;

/// The manager `words` installs a program with for the whole computer: `pip` also for pip3 and `python -m pip`.
/// `None` when they do something else (`globalInstallManager`).
pub(super) fn global_manager<'a>(words: &[&'a str]) -> Option<&'a str> {
    let (name, args) = words.split_first()?;
    let manager = if *name == "pip3" { "pip" } else { name };
    let own = positionals(manager, args);
    let verb = own.first().copied().unwrap_or_default();
    let next = own.get(1).copied().unwrap_or_default();
    let installs = match manager {
        "brew" => ["install", "instal", "reinstall"].contains(&verb),
        "npm" => NPM_INSTALL.contains(&verb) && is_global(manager, args),
        "pnpm" | "bun" => ["add", "install", "i"].contains(&verb) && is_global(manager, args),
        "yarn" => verb == "global" && next == "add",
        "uv" => verb == "tool" && next == "install",
        "pip" => verb == "install" && args.contains(&"--user"),
        "python" | "python3" => {
            let ["-m", "pip", of_pip @ ..] = args else { return None };
            return global_manager(&[&["pip"], of_pip].concat());
        }
        "pipx" => verb == "install" || verb == "ensurepath",
        "go" | "cargo" | "gem" | "port" | "mas" => verb == "install",
        _ => false,
    };
    installs.then_some(manager)
}

const NPM_INSTALL: [&str; 12] =
    ["install", "i", "in", "ins", "inst", "insta", "instal", "isnt", "isnta", "isntal", "isntall", "add"];

/// The flags of one letter a manager has. A word with one dash is several of them only when each letter is one:
/// `-gD` is `-g -D`, but `-loglevel` an option of its own.
fn short_flags(manager: &str) -> &'static str {
    match manager {
        "npm" => "adqsncfgLlmpCSBDEOPHhvwy",
        "pnpm" => "gDPOErwsCFhvy",
        "bun" => "gdDEyfphc",
        _ => "g",
    }
}

/// The options whose value is the next word, which is then no command of the manager.
fn takes_a_value(manager: &str, option: &str) -> bool {
    let options: &[&str] = match manager {
        "npm" => &[
            "--location",
            "-L",
            "--prefix",
            "-C",
            "--registry",
            "-reg",
            "--cache",
            "--userconfig",
            "--globalconfig",
            "--workspace",
            "-w",
            "--loglevel",
            "--tag",
            "--omit",
            "--include",
            "--install-strategy",
        ],
        "pnpm" => {
            &["--dir", "-C", "--filter", "-F", "--registry", "--store-dir", "--config-dir", "--loglevel", "--reporter"]
        }
        "bun" => &["--cwd", "--registry", "--cache-dir", "--config", "-c", "--backend"],
        "yarn" => &["--cwd", "--registry", "--cache-folder", "--modules-folder", "--global-folder", "--prefix"],
        "uv" => &["--directory", "--project", "--cache-dir", "--python", "-p", "--config-file", "--color"],
        "pip" => &[
            "--proxy",
            "--cert",
            "--client-cert",
            "--cache-dir",
            "--log",
            "--timeout",
            "--retries",
            "--exists-action",
            "--python",
        ],
        _ => &[],
    };
    options.contains(&option)
}

/// The words that are neither options nor values of some.
fn positionals<'a>(manager: &str, args: &[&'a str]) -> Vec<&'a str> {
    let mut own = Vec::new();
    let mut rest = args.iter().copied();
    while let Some(arg) = rest.next() {
        if arg == "--" {
            own.extend(rest);
            break;
        }
        if arg.starts_with('-') || (manager == "cargo" && arg.starts_with('+')) {
            if takes_a_value(manager, arg) {
                rest.next();
            }
        } else {
            own.push(arg);
        }
    }
    own
}

/// Whether `manager` installs for the whole computer with `args`, as npm reads them: the last word on it counts.
fn is_global(manager: &str, args: &[&str]) -> bool {
    let mut global = false;
    let mut location = None;
    let mut rest = args.iter().copied();
    while let Some(arg) = rest.next() {
        let flags = arg.strip_prefix('-').filter(|flags| flags.contains('g'));
        match arg {
            "--" => break,
            "--global" | "--global=true" => global = true,
            "--no-global" | "--global=false" => global = false,
            _ if flags.is_some_and(|flags| flags.chars().all(|flag| short_flags(manager).contains(flag))) => {
                global = true;
            }
            "--location" | "-L" => location = rest.next(),
            _ => {
                if let Some(value) = arg.strip_prefix("--location=") {
                    location = Some(value);
                } else if takes_a_value(manager, arg) {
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
    (kind == PlannedKind::Homebrew && global_manager(&of_brew()).is_none())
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
    [
        "PWD",
        "OLDPWD",
        "LANG",
        "HOMEBREW_NO_AUTO_UPDATE",
        "HOMEBREW_BOTTLE_DOMAIN",
        "HOMEBREW_API_DOMAIN",
        "HOMEBREW_NO_INSTALL_CLEANUP",
        "HOMEBREW_NO_ANALYTICS",
        "HOMEBREW_NO_ENV_HINTS",
    ]
    .contains(&name)
        || name.starts_with("LC_")
        || ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"].contains(&name.to_ascii_uppercase().as_str())
}
