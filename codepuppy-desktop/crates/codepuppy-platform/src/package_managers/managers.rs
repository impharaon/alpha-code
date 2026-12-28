//! The package managers of this computer, each once: which of its commands installs a program for the whole computer,
//! who runs that, where the program then lies, and what a user tells it by a variable. Whoever has to know something
//! about one reads it here: what an installation is (`installs`), what may run outside the fence (`installer`), what a
//! fence leaves open for them ([`usual_places`]), and where one puts what it installs (`destinations`).

use std::ffi::OsString;
use std::path::Path;

use codepuppy_permissions::free_writes::{FreeWrite, OpenPlace, ToolHomes};

/// Who runs an installation the user agreed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Runner {
    /// This process, outside the fence. What lies in its folders is run by everything on this computer, so nothing
    /// that runs in a fence may write there.
    Host,
    /// The shell itself, in the fence: its packages bring scripts of their own. Where it installs is open for it.
    Shell,
    /// The launchers the application brings, outside the fence, for the command an extension declares for its add-on
    /// and the user approved. In any other command the shell runs whatever it finds by that name, in the fence.
    Application,
}

/// By what words a command of a manager works for the whole computer.
#[derive(Clone, Copy, Debug)]
pub(super) enum Installs {
    /// One of these commands does.
    By(&'static [&'static str]),
    /// One of these does when it is told to work globally.
    Globally(&'static [&'static str]),
    /// One of these commands of a group of commands does.
    Within(&'static str, &'static [&'static str]),
    /// This one does with this option.
    With(&'static str, &'static str),
    /// This one does unless one of these options says where it installs instead, or that it does not.
    Without(&'static str, &'static [&'static str]),
}

impl Installs {
    /// How many words say what to do, before those that name the packages.
    pub const fn verbs(self) -> usize {
        if matches!(self, Self::Within(..)) { 2 } else { 1 }
    }
}

/// A place in a folder.
#[derive(Clone, Copy, Debug)]
pub(super) enum Held {
    Folder(&'static str),
    /// Several, with a space between their names.
    Folders(&'static str),
    File(&'static str),
    /// What lies in the folder itself.
    Entries,
    NamePrefix(&'static str),
}

impl Held {
    /// What this is of `folder`.
    pub fn of(self, folder: &str) -> Vec<OpenPlace> {
        let at = |name: &str| within(folder, name);
        match self {
            Self::Folder(name) => vec![OpenPlace::Folder(at(name))],
            Self::Folders(names) => names.split(' ').map(|name| OpenPlace::Folder(at(name))).collect(),
            Self::File(name) => vec![OpenPlace::File(at(name))],
            Self::Entries => vec![OpenPlace::Entries(at(""))],
            Self::NamePrefix(name) => vec![OpenPlace::NamePrefix(at(name))],
        }
    }
}

/// What is called `name` in `folder`: without a name the folder itself.
pub(super) fn within(folder: &str, name: &str) -> String {
    let folder = folder.trim_end_matches('/');
    if name.is_empty() { folder.to_owned() } else { format!("{folder}/{name}") }
}

/// What tells where a manager installs. The second of two names is what lies in the folder it tells.
#[derive(Clone, Copy, Debug)]
pub(super) enum Told {
    /// This option of the command.
    Option(&'static str, &'static str),
    /// This variable.
    Variable(&'static str, &'static str),
    /// The manager itself, when it is asked so.
    Itself(&'static [&'static str], &'static str),
    /// The same, when the command has this option.
    With(&'static str, &'static [&'static str], &'static str),
    /// The Python it runs with, when that is asked so.
    ItsPython(&'static [&'static str]),
    /// Nobody told it: this folder of the home of the user, or of the computer.
    Usual(&'static str),
}

/// A folder a manager installs into.
#[derive(Clone, Copy, Debug)]
pub(super) struct Target {
    /// What tells it. The first that names a folder counts.
    pub told: &'static [Told],
    /// What of the folder an installation writes.
    pub holds: &'static [Held],
    /// What only some packages bring there. Nobody is asked for these places alone.
    pub also: &'static [Held],
    /// Where in it the programs are.
    pub programs: &'static [&'static str],
}

/// One package manager.
#[derive(Clone, Copy, Debug)]
pub(super) struct Manager {
    /// What its program is called, the name it goes by first.
    pub names: &'static [&'static str],
    pub runner: Runner,
    pub installs: Installs,
    /// By what words it changes or removes what it installed so, which writes the same places.
    pub changes: Option<Installs>,
    /// Its flags of one letter. A word with one dash is several of them only when each letter is one: `-gD` is
    /// `-g -D`, but `-loglevel` an option of its own.
    pub flags: &'static str,
    /// The options whose value is the next word, which is then no command of it.
    pub valued: &'static [&'static str],
    /// Where it installs. Brew has a way of its own.
    pub targets: &'static [Target],
    /// Where it installs when nobody says that, or the user may not write there.
    pub otherwise: &'static [Target],
    /// Whether it takes the options of a command beside a question.
    pub hears_options: bool,
    /// What an installation that this process runs starts or loads of what is there already: all it has in the first of
    /// its folders, and in all of those that these name. `None` where it does nothing with it.
    pub loads: Option<&'static [Told]>,
    /// Where it installs unless it is told otherwise, by folders of the home of the user.
    pub usual: &'static [(&'static str, &'static [Held])],
    /// What a user tells it by a variable: where it installs, or where it gets that from. Neither a secret nor the way
    /// to a program.
    pub told_by: &'static [&'static str],
}

const fn manager(names: &'static [&'static str], runner: Runner, installs: Installs) -> Manager {
    Manager {
        names,
        runner,
        installs,
        changes: None,
        flags: "g",
        valued: &[],
        targets: &[],
        otherwise: &[],
        hears_options: false,
        loads: None,
        usual: &[],
        told_by: &[],
    }
}

/// All of the folder `told` tells, in which the programs lie or none do.
const fn whole(told: &'static [Told], programs: &'static [&'static str]) -> Target {
    Target { told, holds: WHOLE, also: &[], programs }
}

/// What a prefix holds of the packages of npm.
const IN_PREFIX: [&str; 2] = ["lib/node_modules", "bin"];
const IN_FNM: [&str; 2] = ["installation/lib/node_modules", "installation/bin"];
const PREFIX: &[Held] = &[Held::Folder(IN_PREFIX[0]), Held::Folder(IN_PREFIX[1])];
const WHOLE: &[Held] = &[Held::Folder("")];

const BREW: Manager = Manager {
    // Switches, and where it gets what it installs. A command may set these for it too.
    told_by: &[
        "HOMEBREW_BOTTLE_DOMAIN",
        "HOMEBREW_API_DOMAIN",
        "HOMEBREW_NO_AUTO_UPDATE",
        "HOMEBREW_NO_INSTALL_CLEANUP",
        "HOMEBREW_NO_ANALYTICS",
        "HOMEBREW_NO_ENV_HINTS",
    ],
    ..manager(&["brew"], Runner::Host, Installs::By(&["install", "instal", "reinstall"]))
};
const NPM: Manager = Manager {
    flags: "adqsncfgLlmpCSBDEOPHhvwy",
    valued: &[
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
    // npm links what a package brings to read, and gives up where it cannot.
    targets: &[Target {
        told: &[Told::Itself(&["prefix", "-g"], "")],
        holds: PREFIX,
        also: &[Held::Folder("share/man")],
        programs: &["bin"],
    }],
    hears_options: true,
    changes: Some(Installs::Globally(&[
        "update",
        "up",
        "upgrade",
        "udpate",
        "uninstall",
        "unlink",
        "remove",
        "rm",
        "r",
        "un",
    ])),
    usual: &[(".npm-global", PREFIX), (".local", PREFIX)],
    told_by: &["NPM_CONFIG_PREFIX", "npm_config_prefix", "NPM_CONFIG_REGISTRY", "npm_config_registry"],
    ..manager(
        &["npm"],
        Runner::Shell,
        Installs::Globally(&[
            "install", "i", "in", "ins", "inst", "insta", "instal", "isnt", "isnta", "isntal", "isntall", "add",
        ]),
    )
};
const PNPM: Manager = Manager {
    flags: "gDPOErwsCFhvy",
    valued: &["--dir", "-C", "--filter", "-F", "--registry", "--store-dir", "--config-dir", "--loglevel", "--reporter"],
    // It says where its programs are only when it could write there. Which of the two folders that is goes by its version.
    targets: &[
        whole(
            &[
                Told::Option("--global-dir", ""),
                Told::Itself(&["config", "get", "global-dir"], ""),
                Told::Variable("PNPM_HOME", "global"),
                Told::Usual("Library/pnpm/global"),
            ],
            &[],
        ),
        Target {
            told: &[
                Told::Option("--global-bin-dir", ""),
                Told::Itself(&["config", "get", "global-bin-dir"], ""),
                Told::Variable("PNPM_HOME", ""),
                Told::Usual("Library/pnpm"),
            ],
            holds: &[IN_PNPM[1], IN_PNPM[2], IN_PNPM[3]],
            also: &[],
            programs: &["", "bin"],
        },
    ],
    hears_options: true,
    changes: Some(Installs::Globally(&["update", "up", "upgrade", "uninstall", "remove", "rm", "un"])),
    usual: &[("Library/pnpm", &IN_PNPM)],
    told_by: &["PNPM_HOME"],
    ..manager(&["pnpm"], Runner::Shell, Installs::Globally(&["add", "install", "i"]))
};
/// The programs pnpm installs lie in its home beside its store, which is not one of them.
const IN_PNPM: [Held; 4] = [Held::Folder("global"), Held::Folder("bin"), Held::Folder(".tools"), Held::Entries];
const YARN: Manager = Manager {
    valued: &["--cwd", "--registry", "--cache-folder", "--modules-folder", "--global-folder", "--prefix"],
    // Where it cannot write the folder it was told, it puts its programs elsewhere and says so.
    targets: &[
        whole(&[Told::Option("--global-folder", ""), Told::Itself(&["global", "dir"], "")], &[]),
        whole(
            &[
                Told::Option("--prefix", "bin"),
                Told::Itself(&["config", "get", "prefix"], "bin"),
                Told::Itself(&["global", "bin"], ""),
            ],
            &[""],
        ),
    ],
    hears_options: true,
    changes: Some(Installs::Within("global", &["remove", "upgrade"])),
    usual: &[(".config/yarn/global", WHOLE), (".yarn/bin", WHOLE)],
    told_by: &["YARN_GLOBAL_FOLDER"],
    ..manager(&["yarn"], Runner::Shell, Installs::Within("global", &["add"]))
};
const BUN: Manager = Manager {
    flags: "gdDEyfphc",
    valued: &["--cwd", "--registry", "--cache-dir", "--config", "-c", "--backend"],
    // It says neither before its first package is there.
    targets: &[
        whole(
            &[
                Told::Variable("BUN_INSTALL_GLOBAL_DIR", ""),
                Told::Variable("BUN_INSTALL", "install/global"),
                Told::Usual(".bun/install/global"),
            ],
            &[],
        ),
        whole(
            &[
                Told::Variable("BUN_INSTALL_BIN", ""),
                Told::Itself(&["pm", "bin", "-g"], ""),
                Told::Variable("BUN_INSTALL", "bin"),
                Told::Usual(".bun/bin"),
            ],
            &[""],
        ),
    ],
    changes: Some(Installs::Globally(&["update", "remove", "rm"])),
    told_by: &["BUN_INSTALL_BIN", "BUN_INSTALL_GLOBAL_DIR"],
    ..manager(&["bun"], Runner::Shell, Installs::Globally(&["add", "install", "i"]))
};
const PIP: Manager = Manager {
    valued: &[
        "-i",
        "--index-url",
        "--extra-index-url",
        "-f",
        "--find-links",
        "-c",
        "--constraint",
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
    targets: &[Target {
        told: &[Told::Variable("PYTHONUSERBASE", ""), Told::ItsPython(&["-m", "site", "--user-base"])],
        // By how Python was built, its packages lie in the one or the other.
        holds: &[Held::Folder("bin"), Held::NamePrefix("lib/python")],
        also: &[Held::Folder("lib/python"), Held::Folder("share"), Held::Folder("etc"), Held::Folder("include")],
        programs: &["bin"],
    }],
    usual: &[("Library/Python", WHOLE), (".local/lib", &[Held::NamePrefix("python")])],
    told_by: &["PYTHONUSERBASE", "PIP_INDEX_URL", "PIP_EXTRA_INDEX_URL"],
    ..manager(&["pip", "pip3"], Runner::Shell, Installs::With("install", "--user"))
};
/// Told nothing, it installs into the Python it runs with, which is that of a version manager or of conda then. The
/// extension of the engine cannot tell that from the words, so its folder is asked about like that of a command without
/// a card.
const PIP_IN_ITS_PYTHON: Manager = Manager {
    valued: PIP.valued,
    targets: &[whole(&[Told::ItsPython(&["-I", "-c", ITS_FOLDER])], &["bin"])],
    otherwise: PIP.targets,
    ..manager(
        &["pip", "pip3"],
        Runner::Shell,
        Installs::Without(
            "install",
            &["--user", "--target", "-t", "--prefix", "--root", "--python", "--dry-run", "--help", "-h"],
        ),
    )
};
/// Has a Python say its folder, or [`NOWHERE`] when pip installs nothing there for the whole computer: into an
/// environment of one project, or into a Python that something else looks after, which pip refuses.
const ITS_FOLDER: &str = "import os, sys, sysconfig
managed = os.path.exists(os.path.join(sysconfig.get_path('stdlib'), 'EXTERNALLY-MANAGED'))
print('/' if managed or sys.prefix != sys.base_prefix else sys.prefix)";
/// What a manager says that installs nothing for the whole computer.
pub(super) const NOWHERE: &str = "/";
const UV: Manager = Manager {
    valued: &["--directory", "--project", "--cache-dir", "--python", "-p", "--config-file", "--color"],
    targets: &[
        whole(&[Told::Itself(&["tool", "dir"], "")], &[]),
        whole(&[Told::Itself(&["tool", "dir", "--bin"], "")], &[""]),
    ],
    changes: Some(Installs::Within("tool", &["uninstall", "upgrade"])),
    usual: &[(".local/share/uv/tools", WHOLE)],
    told_by: &[
        "UV_TOOL_DIR",
        "UV_TOOL_BIN_DIR",
        "XDG_BIN_HOME",
        "UV_DEFAULT_INDEX",
        "UV_INDEX_URL",
        "UV_PYTHON_INSTALL_MIRROR",
    ],
    ..manager(&["uv"], Runner::Shell, Installs::Within("tool", &["install"]))
};
const IN_PIPX: &str = "Library/Application Support/pipx";
const PIPX: Manager = Manager {
    valued: &["--python", "--suffix", "--index-url", "-i", "--pip-args", "--preinstall", "--backend"],
    // It cannot be asked in a fence: it ends when it cannot write what it did. `PIPX_HOME` is always told
    // ([`package_manager_variables`]).
    targets: &[
        whole(&[Told::Variable("PIPX_HOME", ""), Told::Usual(IN_PIPX)], &[]),
        whole(&[Told::Variable("PIPX_BIN_DIR", ""), Told::Usual(".local/bin")], &[""]),
        // It gives up where it cannot make this one, whatever it installs.
        whole(&[Told::Variable("PIPX_MAN_DIR", ""), Told::Usual(".local/share/man")], &[]),
        Target {
            told: &[Told::Variable("PIPX_COMPLETION_DIR", ""), Told::Usual(USUAL_DATA)],
            holds: &[],
            also: &[
                Held::Folder("bash-completion/completions"),
                Held::Folder("zsh/site-functions"),
                Held::Folder("fish/vendor_completions.d"),
            ],
            programs: &[],
        },
    ],
    loads: Some(&[Told::Variable("PIPX_DEFAULT_PYTHON", "")]),
    told_by: &["PIPX_HOME", "PIPX_BIN_DIR", "PIPX_MAN_DIR", "PIPX_COMPLETION_DIR", "PIPX_DEFAULT_PYTHON"],
    changes: Some(Installs::By(&[
        "upgrade",
        "upgrade-all",
        "uninstall",
        "uninstall-all",
        "reinstall",
        "reinstall-all",
        "inject",
        "uninject",
    ])),
    ..manager(&["pipx"], Runner::Host, Installs::By(&["install", PUTS_ON_THE_PATH]))
};
const GO: Manager = Manager {
    targets: &[whole(&[Told::Itself(&["env", "GOBIN"], "")], &[""])],
    usual: &[("go/bin", WHOLE)],
    told_by: &["GOPROXY", "GOSUMDB", "GONOSUMDB", "GOPRIVATE"],
    ..manager(&["go"], Runner::Shell, Installs::By(&["install"]))
};
const CARGO: Manager = Manager {
    valued: &[
        "--root",
        "--version",
        "--vers",
        "--git",
        "--branch",
        "--tag",
        "--rev",
        "--path",
        "--registry",
        "--index",
        "--bin",
        "--example",
        "--features",
        "-F",
        "--target",
        "--target-dir",
        "--profile",
        "--jobs",
        "-j",
        "--config",
        "--color",
        "-Z",
        "-C",
    ],
    targets: &[Target {
        told: &[
            Told::Option("--root", ""),
            Told::Variable("CARGO_INSTALL_ROOT", ""),
            Told::Variable("CARGO_HOME", ""),
            Told::Usual(".cargo"),
        ],
        holds: IN_CARGO,
        also: &[],
        programs: &["bin"],
    }],
    changes: Some(Installs::By(&["uninstall"])),
    usual: &[(".cargo", IN_CARGO)],
    told_by: &["CARGO_HOME", "CARGO_INSTALL_ROOT", "RUSTUP_HOME", "RUSTUP_DIST_SERVER", "RUSTUP_UPDATE_ROOT"],
    ..manager(&["cargo"], Runner::Shell, Installs::By(&["install"]))
};
const IN_CARGO: &[Held] = &[Held::Folder("bin"), Held::File(".crates.toml"), Held::File(".crates2.json")];
const GEM: Manager = Manager {
    valued: &[
        "--install-dir",
        "-i",
        "--bindir",
        "-n",
        "--version",
        "-v",
        "--platform",
        "--source",
        "-s",
        "--clear-sources",
    ],
    targets: &[
        Target {
            told: &[
                Told::Option("--install-dir", ""),
                Told::Option("-i", ""),
                Told::With("--user-install", &["env", "gempath"], ""),
                Told::Itself(&["env", "gemdir"], ""),
            ],
            // `Gem::REPOSITORY_SUBDIRECTORIES`: the folder itself may be the home of the user, which nobody opens.
            holds: &[Held::Folders("build_info cache doc extensions gems plugins specifications")],
            also: &[],
            programs: &[],
        },
        whole(
            &[
                Told::Option("--bindir", ""),
                Told::Option("-n", ""),
                Told::Option("--install-dir", "bin"),
                Told::Option("-i", "bin"),
                Told::With("--user-install", &["env", "gempath"], "bin"),
                Told::Itself(&["env", "gemdir"], "bin"),
            ],
            &[""],
        ),
    ],
    loads: Some(&[Told::Itself(&["env", "gempath"], "")]),
    told_by: &["GEM_HOME"],
    ..manager(&["gem"], Runner::Host, Installs::By(&["install"]))
};
const PORT: Manager = Manager {
    targets: &[Target { told: &[Told::Usual("/opt/local")], holds: WHOLE, also: &[], programs: &["bin"] }],
    loads: Some(&[]),
    ..manager(&["port"], Runner::Host, Installs::By(&["install"]))
};
const MAS: Manager = Manager {
    targets: &[whole(&[Told::Usual("/Applications")], &[])],
    ..manager(&["mas"], Runner::Host, Installs::By(&["install"]))
};

/// These run one package and put nothing on the computer that is called by name.
const RUNS_ONE: Manager = manager(&["uvx", "npx"], Runner::Application, Installs::By(&[]));
/// So do these, of which the application has none.
const RUNS_ONE_IN_THERE: Manager = manager(&["bunx", "pnpx"], Runner::Shell, Installs::By(&[]));

const MANAGERS: [&Manager; 16] = [
    &BREW,
    &NPM,
    &PNPM,
    &YARN,
    &BUN,
    &PIP,
    &PIP_IN_ITS_PYTHON,
    &PIPX,
    &UV,
    &CARGO,
    &GO,
    &GEM,
    &PORT,
    &MAS,
    &RUNS_ONE,
    &RUNS_ONE_IN_THERE,
];

/// Whether what an extension declares for its add-on with `program` is run by the launchers of the application.
pub(super) fn is_run_by_the_application(program: &str) -> bool {
    Manager::called(program).is_some_and(|manager| manager.runner == Runner::Application)
}

impl Manager {
    /// The one whose program is called `name`.
    pub fn called(name: &str) -> Option<&'static Self> {
        Self::all_called(name).next()
    }

    /// The same, once for each way it installs.
    pub fn all_called(name: &str) -> impl Iterator<Item = &'static Self> {
        MANAGERS.into_iter().filter(move |manager| manager.names.contains(&name))
    }

    /// The name it goes by.
    pub fn name(&self) -> &'static str {
        self.names.first().copied().unwrap_or_default()
    }
}

/// What a command may set for brew that runs outside the fence.
pub(super) const fn told_to_brew() -> &'static [&'static str] {
    BREW.told_by
}

/// What a user tells them by variables, which `ambient` reads: where one installs, and where it gets that from. An
/// address with a password in it is left out.
pub fn told_by_the_user(ambient: impl Fn(&str) -> Option<OsString>) -> Vec<(&'static str, OsString)> {
    // One value may name several addresses.
    let is_plain = |value: &OsString| {
        let value = value.to_string_lossy();
        value.split("://").skip(1).all(|rest| !rest.split(['/', ',']).next().is_some_and(|host| host.contains('@')))
    };
    told_to_managers().filter_map(|name| Some((name, ambient(name).filter(is_plain)?))).collect()
}

fn told_to_managers() -> impl Iterator<Item = &'static str> {
    MANAGERS.into_iter().flat_map(|manager| manager.told_by).chain(&OF_VERSION_MANAGERS).copied()
}

/// Whether it is known what the variable `name` says to a manager: a mirror in front of a command moves no folder, and
/// what one manager is told of its folder means nothing to another.
pub(super) fn is_understood(name: &str) -> bool {
    told_to_managers().any(|known| known == name)
}

/// By this pipx has the shells of the user look where it installs. It belongs to an installation and brings none itself.
pub(super) const PUTS_ON_THE_PATH: &str = "ensurepath";

/// The folders with one folder for each version of Node, and where in one of them npm installs.
const VERSIONS: [(&str, &[&str]); 7] = [
    (".nvm/versions/node", &IN_PREFIX),
    ("Library/Application Support/fnm/node-versions", &IN_FNM),
    (".local/share/fnm/node-versions", &IN_FNM),
    (".fnm/node-versions", &IN_FNM),
    (".volta/tools/image/node", &IN_PREFIX),
    (".asdf/installs/nodejs", &IN_PREFIX),
    (".local/share/mise/installs/node", &IN_PREFIX),
];
/// What a version manager keeps beside its versions.
const VERSION_MANAGERS: [(&str, &[Held]); 4] = [
    (".volta", &IN_VOLTA),
    (".asdf", &[Held::Folder("shims")]),
    (".local/share/mise", &[Held::Folder("shims")]),
    (".local/state", &[Held::Folder(LINKS_OF_FNM)]),
];
/// Every shell that starts fnm puts a link to its version of Node there, and has no Node at all when it cannot.
const LINKS_OF_FNM: &str = "fnm_multishells";
const IN_VOLTA: [Held; 7] = [
    Held::Folder("tools/image/packages"),
    Held::Folder("tools/user/packages"),
    Held::Folder("tools/user/bins"),
    Held::Folder("tools/shared"),
    Held::Folder("bin"),
    Held::Folder("tmp"),
    Held::Folder("log"),
];
/// Volta stands in for the managers of Node, and installs in its own folder whatever they say.
pub(super) const VOLTA: [Target; 1] = [Target {
    told: &[Told::Variable("VOLTA_HOME", ""), Told::Usual(".volta")],
    holds: &IN_VOLTA,
    also: &[],
    programs: &["bin"],
}];
/// Where each of them keeps its versions, when the user told it: without that its programs find none.
const OF_VERSION_MANAGERS: [&str; 9] = [
    "NVM_DIR",
    "FNM_DIR",
    "FNM_MULTISHELL_PATH",
    "VOLTA_HOME",
    "ASDF_DATA_DIR",
    "ASDF_DIR",
    "MISE_DATA_DIR",
    "MISE_CONFIG_DIR",
    "PYENV_ROOT",
];
/// Where bun installs in its own folder.
const IN_BUN: [Held; 2] = [Held::Folder("install/global"), Held::Folder("bin")];

/// Where they install unless they are told otherwise, which is open in every fence (BR-09). The list comes with the
/// application (`resolvePackageManagerLocations` of `packages/ext/host/main/process-fence-profile.ts`) and is that of
/// macOS, the only system with a fence. Where one of them says it installs elsewhere, that is opened for the one
/// installation the user agreed to.
pub fn usual_places(homes: &ToolHomes) -> Vec<FreeWrite> {
    let ToolHomes { home, config, bun, prefixes, .. } = homes;
    let of = |folder: String, holds: &'static [Held]| holds.iter().flat_map(move |held| held.of(&folder));
    let mut places: Vec<OpenPlace> = of(bun.clone(), &IN_BUN).collect();
    let usual = MANAGERS.into_iter().flat_map(|manager| manager.usual);
    places.extend(usual.flat_map(|(folder, holds)| of(within(home, folder), holds)));
    places.extend(prefixes.iter().flat_map(|prefix| of(prefix.clone(), PREFIX)));
    let versions = VERSIONS.map(|(folder, holds)| (within(home, folder), holds));
    let versions = versions.into_iter().chain([(within(config, "nvm/versions/node"), &IN_PREFIX[..])]);
    let versions = versions.map(|(versions, holds)| FreeWrite::EachVersion { versions, holds });
    let managers = VERSION_MANAGERS.into_iter().flat_map(|(folder, holds)| of(within(home, folder), holds));
    let managers = managers.map(|place| FreeWrite::IfThere(place.path().to_owned()));
    places.into_iter().map(FreeWrite::Place).chain(managers).chain(versions).collect()
}

/// What Cargo writes in its home, `cargo`, while it builds a project: it keeps its cache there, so that the
/// user's configuration, mirrors and credentials apply.
pub fn cargo_caches(cargo: &str) -> Vec<OpenPlace> {
    let in_cargo = |name: &str| format!("{}/{name}", cargo.trim_end_matches('/'));
    let folders = ["registry", "git"].map(|name| OpenPlace::Folder(in_cargo(name)));
    let files = [".package-cache", ".package-cache-mutate", ".global-cache", ".global-cache-journal"];
    folders.into_iter().chain(files.map(|name| OpenPlace::File(in_cargo(name)))).collect()
}

/// The variables that send the caches of the package managers to `caches`, a folder of this application, and
/// what they install for the whole computer to where the user has it, although the engine keeps its own data elsewhere.
/// `go_bin` is `None` where the user told Go themselves, and `is_told` says so of another variable.
pub fn package_manager_variables(
    caches: &str,
    homes: &ToolHomes,
    go_bin: Option<&str>,
    is_told: impl Fn(&str) -> bool,
) -> Vec<(String, String)> {
    let cache = |name: &str| format!("{}/{name}", caches.trim_end_matches('/'));
    let named = |name: &str, path: String| (name.to_owned(), path);
    let mut variables = vec![
        named("BUN_INSTALL_CACHE_DIR", cache("bun/install-cache")),
        named("BUN_RUNTIME_TRANSPILER_CACHE_PATH", cache("bun/transpiler-cache")),
        named("YARN_CACHE_FOLDER", cache("yarn/cache")),
        // The folder yarn 2 and later keep their cache in goes by the name of the one yarn 1 installs into. They take the
        // last variable that means it, which this one does to them alone.
        named("YARN_GLOBAL__FOLDER", cache("yarn/berry")),
        named("npm_config_cache", cache("npm/cache")),
        named("PIP_CACHE_DIR", cache("pip/cache")),
        named("UV_CACHE_DIR", cache("uv/cache")),
        named("UV_PYTHON_INSTALL_DIR", cache("uv/python")),
        // Beside the home of the user, where an old one keeps this, a fence lets it write nothing.
        named("GEM_SPEC_CACHE", cache("gem/specs")),
        // It keeps what it checked of a module there too.
        named("GOPATH", cache("go/gopath")),
        named("GOMODCACHE", cache("go/mod")),
        named("GOCACHE", cache("go/build")),
    ];
    let data = homes.data.trim_end_matches('/');
    let beside_data = data.rsplit_once('/').map_or(data, |(folder, _)| folder);
    let installs = [
        named("BUN_INSTALL", homes.bun.clone()),
        named("YARN_GLOBAL_FOLDER", in_data(homes, ".config/yarn/global", "yarn/global")),
        named("PNPM_HOME", format!("{}/Library/pnpm", homes.home)),
        named("UV_TOOL_DIR", format!("{data}/uv/tools")),
        named("UV_TOOL_BIN_DIR", format!("{beside_data}/bin")),
        named("MISE_DATA_DIR", format!("{data}/mise")),
        named("PIPX_HOME", pipx_home(homes)),
    ];
    // The one uv takes when it is told no other.
    let is_told = |name: &str| is_told(name) || name == "UV_TOOL_BIN_DIR" && is_told("XDG_BIN_HOME");
    variables.extend(installs.into_iter().filter(|(name, _)| !is_told(name)));
    // pnpm reads them under both names, by its version.
    for folder in ["pnpm/store", "pnpm/cache", "pnpm/state"] {
        let name = folder.trim_start_matches("pnpm/");
        let of = |prefix| named(&format!("{prefix}_config_{name}_dir"), cache(folder));
        variables.extend(["pnpm", "npm"].map(of));
    }
    variables.extend(go_bin.map(|folder| named("GOBIN", folder.to_owned())));
    variables
}

/// Where pipx keeps what it installs when nobody told it: where it once did, as long as that is there, or by the folder
/// the user has for data.
fn pipx_home(homes: &ToolHomes) -> String {
    let once = format!("{}/.local/pipx", homes.home);
    if Path::new(&once).is_dir() {
        return once;
    }
    in_data(homes, IN_PIPX, "pipx")
}

/// What a tool of the user keeps in `usual` of the home, or in `named` of the folder for data they name.
fn in_data(ToolHomes { home, data, .. }: &ToolHomes, usual: &str, named: &str) -> String {
    let is_usual = *data == format!("{home}/{USUAL_DATA}");
    if is_usual { format!("{home}/{usual}") } else { format!("{data}/{named}") }
}

/// The folder for data in the home of a user who names no other.
pub const USUAL_DATA: &str = ".local/share";

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use codepuppy_permissions::free_writes::configuration_files;
    use serde_json::Value;

    use super::*;

    /// What the released functions say of the same user (`tests/samples/sources.json`).
    fn released() -> Value {
        serde_json::from_str(include_str!("../../../../tests/samples/free-writes.v1.json")).unwrap()
    }

    fn homes() -> ToolHomes {
        let own = |name: &str| format!("/Users/u/{name}");
        ToolHomes {
            home: "/Users/u".to_owned(),
            config: own(".config"),
            data: own(".local/share"),
            bun: own(".bun"),
            cargo: own(".cargo"),
            prefixes: ["/opt/homebrew", "/usr/local"].map(str::to_owned).to_vec(),
        }
    }

    /// The kind and the path or expression of a place, as the released list has them.
    fn rule(place: &OpenPlace) -> (String, String) {
        let escaped = |path: &str| path.replace('.', "\\.");
        let (kind, value) = match place {
            OpenPlace::Folder(path) => ("subpath", path.clone()),
            OpenPlace::File(path) => ("literal", path.clone()),
            OpenPlace::Entries(path) => ("regex", format!("^{}/[^/]+$", escaped(path))),
            OpenPlace::NamePrefix(path) => ("regex", format!("^{}[^/]+(/.*)?$", escaped(path))),
        };
        (kind.to_owned(), value)
    }

    fn listed(entries: &Value, path: &str) -> BTreeSet<(String, String)> {
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        entries.as_array().unwrap().iter().map(|entry| (text(&entry["kind"]), text(&entry[path]))).collect()
    }

    #[test]
    fn the_places_are_those_of_the_released_client() {
        let released = released();
        let installs = released["globalInstall"].as_array().unwrap();
        let (existing, made): (Vec<_>, Vec<_>) =
            installs.iter().cloned().partition(|entry| entry["onlyIfExisting"] == true);
        let mut places = listed(&Value::Array(made), "value");
        places.extend(listed(&released["configuration"], "path"));
        let (mut own, mut of_managers) = (BTreeSet::new(), BTreeSet::new());
        for line in configuration_files(&homes()).into_iter().chain(usual_places(&homes())) {
            match line {
                FreeWrite::Place(place) => assert!(own.insert(rule(&place)), "{place:?} is listed twice"),
                FreeWrite::IfThere(folder) => assert!(of_managers.insert(rule(&OpenPlace::Folder(folder)))),
                FreeWrite::EachVersion { versions, holds } => {
                    let each = versions.replace('.', "\\.");
                    let within = if *holds == IN_FNM { "installation/" } else { "" };
                    assert!(holds.iter().map(|held| held.strip_prefix(within).unwrap()).eq(IN_PREFIX));
                    let value = format!("^{each}/[^/]+/{within}(lib/node_modules|bin)(/.*)?$");
                    assert!(of_managers.insert(("regex".to_owned(), value)));
                }
            }
        }
        assert_eq!(own, places);
        // The released client leaves the shells of fnm without a Node.
        assert!(of_managers.remove(&rule(&OpenPlace::Folder(format!("/Users/u/.local/state/{LINKS_OF_FNM}")))));
        assert_eq!(of_managers, listed(&Value::Array(existing), "value"));
        let in_home = listed(&released["cache"], "value").into_iter().filter(|(_, path)| !path.starts_with("/data/"));
        assert_eq!(cargo_caches("/Users/u/.cargo").iter().map(rule).collect::<BTreeSet<_>>(), in_home.collect());
    }

    /// The caches go where the released client sends them. Where something is installed is the user's to say, and the
    /// released client sends uv and yarn elsewhere and overrules Cargo, bun and pnpm.
    #[test]
    fn the_variables_keep_the_caches_here_and_leave_the_programs_to_the_user() {
        let of = |go_bin, told: &[&str]| -> BTreeMap<String, String> {
            let is_told = |name: &str| told.contains(&name);
            let variables = package_manager_variables("/data/package-managers", &homes(), go_bin, is_told);
            let own: BTreeMap<_, _> = variables.iter().cloned().collect();
            assert_eq!(own.len(), variables.len());
            own
        };
        let mut released: BTreeMap<String, String> = serde_json::from_value(released()["env"].clone()).unwrap();
        released.remove("CARGO_INSTALL_ROOT");
        let berry = released.remove("YARN_GLOBAL_FOLDER").unwrap();
        released.insert("YARN_GLOBAL__FOLDER".to_owned(), berry);
        released.insert("GEM_SPEC_CACHE".to_owned(), "/data/package-managers/gem/specs".to_owned());
        let installs = [
            ("YARN_GLOBAL_FOLDER", "/Users/u/.config/yarn/global"),
            ("UV_TOOL_DIR", "/Users/u/.local/share/uv/tools"),
            ("UV_TOOL_BIN_DIR", "/Users/u/.local/bin"),
            ("MISE_DATA_DIR", "/Users/u/.local/share/mise"),
            ("PIPX_HOME", "/Users/u/Library/Application Support/pipx"),
        ];
        released.extend(installs.map(|(name, folder)| (name.to_owned(), folder.to_owned())));
        assert_eq!(of(Some("/Users/u/go/bin"), &[]), released);
        for name in
            ["GOBIN", "BUN_INSTALL", "PNPM_HOME", "UV_TOOL_BIN_DIR"].into_iter().chain(installs.map(|(name, _)| name))
        {
            released.remove(name);
        }
        let told = [
            "BUN_INSTALL",
            "YARN_GLOBAL_FOLDER",
            "PNPM_HOME",
            "UV_TOOL_DIR",
            "XDG_BIN_HOME",
            "MISE_DATA_DIR",
            "PIPX_HOME",
        ];
        assert_eq!(of(None, &told), released);
    }

    #[test]
    fn what_the_user_tells_them_passes_without_a_password() {
        let told = |name: &str, value: &str| {
            let all = told_by_the_user(|asked| (asked == name).then(|| value.into()));
            !all.is_empty()
        };
        for (name, value) in [
            ("PNPM_HOME", "/Users/u/pnpm"),
            ("VOLTA_HOME", "/Volumes/x@y/volta"),
            ("PIP_INDEX_URL", "https://pypi.example/simple"),
            ("GOPROXY", "https://a.example,https://b.example/@v,direct"),
        ] {
            assert!(told(name, value), "{name}");
        }
        assert!(!told("PIP_INDEX_URL", "https://me:secret@pypi.example/simple"));
        assert!(!told("GOPROXY", "https://a.example,https://me:secret@b.example,direct"));
        assert!(!told("SOME_TOKEN", "x"));
    }
}
