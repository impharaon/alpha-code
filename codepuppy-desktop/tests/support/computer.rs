//! The computer of a user who installs programs in a chat of the packaged application: a home of its own with the real
//! package managers of this computer copied into it, the registries they fetch from, and the application in front.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs::Permissions;
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::candidate::*;
use crate::entrypoints::*;
use crate::production::{CountingKeys, account_of};
use crate::support::*;
use crate::{home, rail};
use codepuppy_contracts::entities::{AccountId, EnginePurpose, SessionId};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_desktop::bindings::sidebar::NEW_CHAT_KEY;
use codepuppy_desktop::composition::managed_engine::ManagedEngineActivator;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_permissions::partitions::account_partition;
use codepuppy_permissions::tool_policy::{ToolPolicyPartition, tool_policy_document};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::Locale;
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use feature_conversation::{APPROVAL, ApprovalAnswer, COMPOSER, FeatureAction};
use feature_workspace::{TERMINAL_SCREEN_KEY, WorkspaceTab};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// What the application is started with, which is this program once more.
const CHILD: &str = "CODEPUPPY_INSTALLS_CHILD";
pub const SUBJECT: &str = "acct_installs";
/// Somebody else at the same computer.
pub const ANOTHER: &str = "acct_another";
const REGISTRY: &str = include_str!("registry.mjs");
/// The add-on of an application, for Node and for Python.
const ADD_ON: &str = include_str!("addon.js");
const PYTHON_ADD_ON: &str = include_str!("addon.py");
/// What an application has that is opened from its folder. Nothing of whoever runs this is on it.
pub const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// What is of whoever runs this, or of everybody at this computer.
const OF_OTHERS: [&str; 3] = ["/Users/", "/opt/homebrew", "/usr/local"];
/// Where a manager reads in the home of its user where to install.
const SETTINGS: [&str; 9] = [
    ".zprofile",
    ".zshrc",
    ".npmrc",
    ".yarnrc",
    ".bunfig.toml",
    ".homebrew/brew.env",
    ".cargo/config.toml",
    ".config/uv/uv.toml",
    "Library/Preferences/pnpm/rc",
];
/// The parts of a card.
pub const ONCE: &str = "allow-once";
pub const ALWAYS: &str = "allow-always";
pub const DENY: &str = "deny";

/// The computer of the user of one test.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Computer {
    /// Everything lies in it. It is no temporary folder: those are open in every fence.
    pub folder: PathBuf,
    platform: String,
    gateway: u16,
    script: String,
    registry: SocketAddr,
    /// The proxy the user reaches the registry through.
    proxy: u16,
}

impl Computer {
    pub fn home(&self) -> PathBuf {
        self.folder.join("home")
    }

    pub fn project(&self) -> PathBuf {
        self.home().join("work")
    }

    pub fn brew(&self) -> PathBuf {
        self.folder.join("brew")
    }

    fn certificate(&self) -> PathBuf {
        self.folder.join("registry/certificate.pem")
    }

    /// Takes the registry off the network, or puts it back.
    pub fn unplug(&self, is_off: bool) {
        let file = self.folder.join("registry/unplugged");
        if is_off { std::fs::write(file, b"").unwrap() } else { std::fs::remove_file(file).unwrap() }
    }

    fn machine(&self) -> Machine {
        let at = |path: PathBuf| TempRoot::borrowed(path, BuildChannel::Dev);
        let platform = Platform { url: self.platform.clone(), state: Arc::default() };
        let keys = CountingKeys::kept_in(self.folder.join("key-store"));
        let world = World::among(
            at(self.folder.join("data")),
            at(self.project()),
            keys,
            platform,
            ToUpstream::at(self.registry),
        );
        let clock = world.clock.clone();
        let gateway = Gateway::of(self.gateway, self.script.clone());
        let mut machine = Machine::behind(gateway, world, &self.folder, clock, 0);
        machine.homebrew.push(self.brew());
        machine.asks_login_shell = true;
        machine
    }

    /// What in `text` leads out of this computer, to a folder of whoever runs this.
    fn leads_out<'a>(&self, text: &'a str) -> Option<&'a str> {
        let own = self.folder.to_str().unwrap();
        let is_foreign = |line: &&str| {
            let mut at = OF_OTHERS.iter().flat_map(|of| line.match_indices(of));
            at.any(|(at, _)| !line[at..].starts_with(own))
        };
        text.lines().find(is_foreign)
    }

    /// Stops before the application starts when an installation could land with whoever runs this: by a variable, by a
    /// file a manager reads, or because the manager is theirs. No manager is asked: some write as soon as they run.
    fn stands_alone(&self) {
        for name in ["HOME", "CFFIXED_USER_HOME"] {
            assert_eq!(std::env::var_os(name).map(PathBuf::from), Some(self.home()), "{name} is not of this computer");
        }
        let told = std::env::vars().filter(|(name, _)| ![CHILD, CANDIDATE_APP].contains(&name.as_str()));
        let told: String = told.map(|(name, value)| format!("{name}={value}\n")).collect();
        assert_eq!(self.leads_out(&told), None, "the application would be told of a folder of whoever runs this");
        let (_, theirs) = self.own(
            "/usr/bin/env; for name in brew npm pnpm yarn bun pip3 pipx uv cargo go gem; do command -v $name; done",
        );
        assert_eq!(self.leads_out(&theirs), None, "a terminal of the user would lead to whoever runs this");
        // The npm of Homebrew brings a file that names its prefix.
        let npm = theirs.lines().find(|line| line.starts_with('/') && line.ends_with("/bin/npm"));
        let brings = npm.map(|npm| Path::new(npm).ancestors().nth(2).unwrap().join("lib/node_modules/npm/npmrc"));
        for file in SETTINGS.iter().map(|name| self.home().join(name)).chain(brings) {
            let says = std::fs::read_to_string(&file).unwrap_or_default();
            assert_eq!(self.leads_out(&says), None, "{} leads to whoever runs this", file.display());
        }
    }

    /// `program` as this user starts it. It is told nothing by whoever runs this: one variable of theirs that names a
    /// folder (`BUN_INSTALL`, `CARGO_HOME`) and what is installed here lands on their computer.
    pub fn has<'a>(&self, program: &'a mut Command) -> &'a mut Command {
        program.env_clear().envs(["USER", "LOGNAME", "TMPDIR"].map(|name| (name, std::env::var(name).unwrap())));
        home::live_in(program, &self.home())
            .env("PATH", SYSTEM_PATH)
            .env("SHELL", "/bin/zsh")
            .env("NODE_EXTRA_CA_CERTS", self.certificate())
            .env("HTTPS_PROXY", format!("http://127.0.0.1:{}", self.proxy))
            .stdin(Stdio::null())
    }

    /// What `line` says in a terminal of the user, outside of the application, and how it ends.
    pub fn own(&self, line: &str) -> (i32, String) {
        let mut shell = Command::new("/bin/zsh");
        let shell = self.has(&mut shell).env("TERM", "xterm-256color");
        let done = shell.args(["-il", "-c", &format!("({line}) 2>&1")]).current_dir(self.project()).output().unwrap();
        (done.status.code().unwrap_or(-1), String::from_utf8_lossy(&done.stdout).into_owned())
    }

    /// Has every shell of the user start with `path` before what the system has, and then with `more`.
    pub fn shells_start_with(&self, path: &[PathBuf], more: &str) {
        let path: String = path.iter().map(|folder| format!("{}:", folder.display())).collect();
        let trusted = self.certificate();
        let text =
            format!("export NODE_EXTRA_CA_CERTS='{}'\nexport PATH='{path}{SYSTEM_PATH}'\n{more}\n", trusted.display());
        write(&self.home().join(".zprofile"), text.as_bytes());
        write(&self.home().join(".zshrc"), b"");
    }

    /// Node and npm in `prefix`, as Node itself is delivered.
    pub fn node_in(&self, prefix: &Path, runtime: &Path) {
        copied(runtime, &prefix.join("bin/node"));
        assert!(brought("npm", prefix), "this needs an `npm` on the PATH, which it copies");
        symlink("../lib/node_modules/npm/bin/npx-cli.js", prefix.join("bin/npx")).unwrap();
    }

    /// The user switched the running of commands on in the settings.
    pub fn switches_commands_on(&self) {
        let account = account_partition(AccountId::new(SUBJECT).ok().as_ref());
        let partition = ToolPolicyPartition::new(account.key(), "user-global").unwrap();
        let digest = Sha256Digest::hash_bytes(br#"{"kind":"codepuppy-app-builtin"}"#);
        let record = json!({
            "selector": { "level": "tool", "canonical": "builtin::shell" }, "state": "enabled",
            "bindingDigest": format!("sha256:{}", digest.to_hex()),
        });
        let document = tool_policy_document(&partition, &[serde_json::from_value(record).unwrap()]).unwrap();
        let folder = self.folder.join("data/opencode/data/opencode/codepuppy-tool-policy");
        write(&folder.join(partition.file_name()), &document);
    }

    /// The pipx of this computer in the Homebrew of the user, with a Python of its own there. Returns whether there is
    /// one and such a Python.
    pub fn has_pipx(&self) -> bool {
        let (Some(pipx), Some(python)) = (of_this_computer("pipx"), of_this_computer("python3.11")) else {
            return false;
        };
        let brew = self.brew();
        let own = brew.join("Cellar/pipx/1.0.0/libexec");
        copied(python.ancestors().nth(2).unwrap(), &brew.join("Cellar/python@3.11/3.11.0"));
        for (link, leads_to) in [
            ("opt/python@3.11", "../Cellar/python@3.11/3.11.0"),
            ("Cellar/pipx/1.0.0/bin/pipx", "../libexec/bin/pipx"),
            ("bin/pipx", "../Cellar/pipx/1.0.0/bin/pipx"),
        ] {
            std::fs::create_dir_all(brew.join(link).parent().unwrap()).unwrap();
            symlink(leads_to, brew.join(link)).unwrap();
        }
        let python = brew.join("opt/python@3.11/bin/python3.11");
        did(self.has(&mut Command::new(&python)).args(["-m", "venv", "--without-pip"]).arg(&own));
        let packages = pipx.ancestors().nth(2).unwrap().join("lib").read_dir().unwrap().next().unwrap().unwrap().path();
        for package in packages.join("site-packages").read_dir().unwrap().flatten() {
            copied(&package.path(), &own.join("lib/python3.11/site-packages").join(package.file_name()));
        }
        // That of Homebrew names the Python it was made for, which is the one of this computer.
        let names = own.join("lib/python3.11/site-packages/pipx/interpreter.py");
        let text = std::fs::read_to_string(&names).unwrap();
        let lines = text.lines().map(|line| match line.split_once("return '/opt/homebrew/") {
            Some((before, _)) => format!("{before}return '{}'\n", python.display()),
            None => format!("{line}\n"),
        });
        let text: String = lines.collect();
        assert!(!text.contains("/opt/homebrew"), "this pipx would use the Python of whoever runs this");
        std::fs::write(&names, text).unwrap();
        // It wants the pip that comes with the Python it was made for.
        let made_for = std::fs::canonicalize(pipx.ancestors().nth(2).unwrap().join("bin/python")).unwrap();
        let versions = made_for.ancestors().nth(2).unwrap().join("lib").read_dir().unwrap().flatten();
        let comes_with = |lib: PathBuf| lib.join("ensurepip/_bundled").read_dir().ok()?.flatten().next();
        let pip = versions.map(|version| version.path()).find_map(comes_with).unwrap();
        let bundled = brew.join("opt/python@3.11/lib/python3.11/ensurepip");
        copied(&pip.path(), &bundled.join("_bundled").join(pip.file_name()));
        let version = pip.file_name().to_str().unwrap().split('-').nth(1).unwrap().to_owned();
        let text = std::fs::read_to_string(bundled.join("__init__.py")).unwrap();
        let line = text.lines().find(|line| line.starts_with("_PIP_VERSION = ")).unwrap();
        let text = text.replacen(line, &format!("_PIP_VERSION = \"{version}\""), 1);
        std::fs::write(bundled.join("__init__.py"), text).unwrap();
        let runs = "import sys\nfrom pipx.__main__ import cli\nsys.exit(cli())\n";
        script(&own.join("bin/pipx"), &format!("#!{}\n{runs}", own.join("bin/python").display()));
        true
    }

    /// The pyenv of this computer in the home of the user, with one version of Python, which every shell starts with.
    /// Falls back to a real-layout pyenv stand-in around the copied Python when pyenv is not installed on this machine.
    pub fn has_pyenv(&self) -> Option<PathBuf> {
        let python = of_this_computer("python3.11")?;
        let root = self.home().join(".pyenv");
        if let Some(pyenv) = of_this_computer("pyenv") {
            for part in ["bin", "libexec", "pyenv.d", "completions"] {
                copied(&pyenv.ancestors().nth(2).unwrap().join(part), &root.join(part));
            }
        } else {
            // Real pyenv layout: `$PYENV_ROOT/bin/pyenv`, `$PYENV_ROOT/version`, `$PYENV_ROOT/versions/<ver>/bin`,
            // and executable shims in `$PYENV_ROOT/shims/<prog>` starting with `#!/usr/bin/env bash` (matching real
            // pyenv so `destinations::python_of` resolves to the sibling `python3` shim and `shims_of` opens `shims`).
            script(
                &root.join("bin/pyenv"),
                r#"#!/bin/sh
set -eu
ROOT="${PYENV_ROOT:-$HOME/.pyenv}"
VER="$(cat "$ROOT/version")"
VBIN="$ROOT/versions/$VER/bin"
SHIMS="$ROOT/shims"
cmd="${1:-}"
shift || true
case "$cmd" in
  rehash)
    mkdir -p "$SHIMS"
    for f in "$SHIMS"/*; do
      [ -e "$f" ] || continue
      base="$(basename "$f")"
      [ -x "$VBIN/$base" ] || rm -f "$f"
    done
    for f in "$VBIN"/*; do
      [ -e "$f" ] && [ -x "$f" ] || continue
      base="$(basename "$f")"
      shim="$SHIMS/$base"
      if [ ! -x "$shim" ]; then
        printf '#!/usr/bin/env bash\nexec "%s/bin/pyenv" exec "%s" "$@"\n' "$ROOT" "$base" > "$shim"
        chmod 755 "$shim"
      fi
    done
    ;;
  exec)
    prog="$1"
    shift
    status=0
    "$VBIN/$prog" "$@" || status=$?
    needs_rehash=0
    case "$prog" in
      pip|pip3|pip3.11)
        case "${1:-}" in install|uninstall) needs_rehash=1 ;; esac
        ;;
      python|python3|python3.11)
        if [ "${1:-}" = "-m" ] && [ "${2:-}" = "pip" ]; then
          case "${3:-}" in install|uninstall) needs_rehash=1 ;; esac
        fi
        ;;
    esac
    if [ "$needs_rehash" = "1" ]; then
      "$ROOT/bin/pyenv" rehash
    fi
    exit "$status"
    ;;
  which)
    printf '%s\n' "$VBIN/$1"
    ;;
  prefix)
    printf '%s\n' "$ROOT/versions/$VER"
    ;;
  version-name)
    printf '%s\n' "$VER"
    ;;
  *)
    exit 1
    ;;
esac
"#,
            );
        }
        let version = root.join("versions/3.11.0");
        copied(python.ancestors().nth(2).unwrap(), &version);
        // This one comes from a manager that keeps it for itself. What pyenv builds has no such note.
        std::fs::remove_file(version.join("lib/python3.11/EXTERNALLY-MANAGED")).ok();
        let pip = "import sys\nfrom pip._internal.cli.main import main\nsys.exit(main())\n";
        for name in ["pip", "pip3"] {
            let own = version.join("bin").join(name);
            std::fs::remove_file(&own).ok();
            script(&own, &format!("#!{}\n{pip}", version.join("bin/python3.11").display()));
        }
        write(&root.join("version"), b"3.11.0\n");
        let path = [root.join("shims"), root.join("bin")];
        let mut finds = Command::new(root.join("bin/pyenv"));
        did(self
            .has(&mut finds)
            .arg("rehash")
            .env("PYENV_ROOT", &root)
            .env("PATH", format!("{}:{SYSTEM_PATH}", path[1].display())));
        self.shells_start_with(&path, &format!("export PYENV_ROOT='{}'", root.display()));
        Some(version)
    }

    /// How many times somebody asked the registry for `package`.
    pub fn was_fetched(&self, package: &str) -> usize {
        let heard = std::fs::read_to_string(self.folder.join("registry/heard")).unwrap_or_default();
        heard.lines().filter(|line| line.contains(&format!("/{package}"))).count()
    }

    /// Sources in the project of the user that install one program each, without a registry: a wheel for each of
    /// `wheels`, a crate, a module of Go and a gem.
    pub fn has_sources(&self, wheels: &[&str]) {
        let at = |path: &str| self.project().join(path);
        for name in wheels {
            self.has_wheel(name, &format!("def main():\n    print(\"{name} 1.0.0\")\n"), &self.project());
        }
        write(&at("crate/Cargo.toml"), b"[package]\nname = \"cp-crate\"\nversion = \"1.0.0\"\nedition = \"2021\"\n");
        write(&at("crate/src/main.rs"), b"fn main() {\n    println!(\"cp-crate 1.0.0\");\n}\n");
        write(&at("cp-go/go.mod"), b"module example.invalid/cp-go\n\ngo 1.21\n");
        write(&at("cp-go/main.go"), b"package main\n\nfunc main() { println(\"cp-go 1.0.0\") }\n");
        let gem = self.folder.join("sources/gem");
        script(&gem.join("bin/cp-gem"), "#!/usr/bin/env ruby\nputs \"cp-gem 1.0.0\"\n");
        let described = "Gem::Specification.new do |gem|\n  gem.name = 'cp-gem'\n  gem.version = '1.0.0'\n  \
                         gem.summary = 'Made for a test'\n  gem.authors = ['lab']\n  gem.files = ['bin/cp-gem']\n  \
                         gem.bindir = 'bin'\n  gem.executables = ['cp-gem']\nend\n";
        write(&gem.join("cp-gem.gemspec"), described.as_bytes());
        let mut builds = Command::new("/usr/bin/gem");
        did(home::live_in(&mut builds, &self.home()).args(["build", "cp-gem.gemspec"]).current_dir(&gem));
        copied(&gem.join("cp-gem-1.0.0.gem"), &at("cp-gem-1.0.0.gem"));
    }

    /// A wheel of the package `name` in `folder`, whose program is the `main` of `module`.
    fn has_wheel(&self, name: &str, module: &str, folder: &Path) {
        let (package, sources) = (name.replace('-', "_"), self.folder.join("sources").join(name));
        let info = format!("{package}-1.0.0.dist-info");
        let files = [
            (format!("{package}.py"), module.to_owned()),
            (format!("{info}/METADATA"), format!("Metadata-Version: 2.1\nName: {name}\nVersion: 1.0.0\n")),
            (
                format!("{info}/WHEEL"),
                String::from("Wheel-Version: 1.0\nGenerator: lab\nRoot-Is-Purelib: true\nTag: py3-none-any\n"),
            ),
            (format!("{info}/entry_points.txt"), format!("[console_scripts]\n{name} = {package}:main\n")),
        ];
        let mut record: String = files.iter().map(|(path, _)| format!("{path},,\n")).collect();
        record.push_str(&format!("{info}/RECORD,,\n"));
        for (path, text) in files.iter().chain([&(format!("{info}/RECORD"), record.clone())]) {
            write(&sources.join(path), text.as_bytes());
        }
        std::fs::create_dir_all(folder).unwrap();
        let wheel = folder.join(format!("{package}-1.0.0-py3-none-any.whl"));
        did(Command::new("/usr/bin/zip").arg("-qr").arg(wheel).arg(".").current_dir(sources));
    }

    /// The add-on of an application in each form an extension can name it in, beside the package `cp-addon` of the
    /// registry: a script and a wheel among what the user downloaded, and a module in their project. `uvx` takes its
    /// Python from `pythons`, a copy of what the application pins, where there is one.
    pub fn has_add_on(&self, pythons: Option<&Path>) -> String {
        // `bunx` keeps what it fetched where the temporary files of the user are, and would run that of an earlier time.
        let kept = format!("bunx-{}-cp-addon@latest", self.folder.metadata().unwrap().uid());
        std::fs::remove_dir_all(std::env::temp_dir().join(kept)).ok();
        let downloads = self.home().join("Downloads");
        write(&downloads.join("addon.js"), ADD_ON.as_bytes());
        self.has_wheel("cp-addon", PYTHON_ADD_ON, &downloads);
        write(&self.project().join("cp_addon.py"), PYTHON_ADD_ON.as_bytes());
        let Some(pythons) = pythons else { return String::new() };
        let mirror = self.folder.join("mirror");
        for python in pythons.read_dir().unwrap().flatten() {
            let name = python.file_name().into_string().unwrap();
            copied(&python.path(), &mirror.join(name.split_once('-').unwrap().1));
        }
        format!("export UV_NO_INDEX=1\nexport UV_PYTHON_INSTALL_MIRROR='file://{}'", mirror.display())
    }

    /// What the user wrote into the file npm is configured with.
    pub fn npm_is_told(&self, lines: &str) {
        let text = format!("fetch-retries=0\nupdate-notifier=false\n{lines}\n");
        write(&self.home().join(".npmrc"), text.as_bytes());
    }

    /// A Homebrew in a folder of its own, with a tap of formulas made for this, one that does not build and one that
    /// does not end among them.
    pub fn homebrew(&self) {
        let (brew, ours) = (self.brew(), PathBuf::from("/opt/homebrew"));
        for folder in ["bin", "Cellar", "opt", "Library/Taps/cp"] {
            std::fs::create_dir_all(brew.join(folder)).unwrap();
        }
        for part in [".git", "Library/Homebrew", "bin/brew"] {
            copied(&ours.join(part), &brew.join(part));
        }
        let quiet = ["AUTO_UPDATE", "ANALYTICS", "INSTALL_CLEANUP", "ENV_HINTS", "INSTALL_FROM_API"];
        let quiet: String = quiet.iter().map(|what| format!("HOMEBREW_NO_{what}=1\n")).collect();
        let trusts = self.folder.join("registry/curlrc");
        write(&trusts, format!("cacert = \"{}\"\n", self.certificate().display()).as_bytes());
        let told = format!("{quiet}HOMEBREW_CURLRC={}\n", trusts.display());
        write(&self.home().join(".homebrew/brew.env"), told.as_bytes());
        let tap = brew.join("Library/Taps/cp/homebrew-lab");
        let formula = |name: &str, class: &str, url: &str, archive: &Path, builds: &str| {
            let sum = did(Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(archive));
            let formula = format!(
                "class {class} < Formula\n  desc \"Made for a test\"\n  homepage \"https://example.com\"\n  url \"{url}\"\n  \
                 sha256 \"{}\"\n  license \"MIT\"\n  def install\n    {builds}\n  end\nend\n",
                sum.split_whitespace().next().unwrap(),
            );
            write(&tap.join(format!("Formula/{name}.rb")), formula.as_bytes());
        };
        for (name, class) in [
            ("cp-tiny", "CpTiny"),
            ("cp-other", "CpOther"),
            ("cp-fifth", "CpFifth"),
            ("cp-sixth", "CpSixth"),
            ("cp-broken", "CpBroken"),
            ("cp-stays", "CpStays"),
        ] {
            let builds = match name {
                "cp-broken" => String::from("odie \"there is no compiler on this computer\""),
                "cp-stays" => String::from("system \"/bin/sleep\", \"86123\""),
                name => format!("bin.install \"{name}\""),
            };
            let sources = self.folder.join("sources");
            let program = sources.join(format!("{name}-1.0.0")).join(name);
            script(&program, &format!("#!/bin/sh\necho \"{name} 1.0.0\"\n"));
            let archive = sources.join(format!("{name}-1.0.0.tar.gz"));
            did(Command::new("/usr/bin/tar")
                .arg("-C")
                .arg(&sources)
                .arg("-czf")
                .arg(&archive)
                .arg(format!("{name}-1.0.0")));
            formula(name, class, &format!("file://{}", archive.display()), &archive, &builds);
        }
        // This one comes from the registry of npm, as many do.
        let (fetched, port) = (self.folder.join("sources/cp-seventh.tgz"), self.registry.port());
        let url = |port: &str| format!("https://registry.npmjs.org{port}/cp-seventh/-/cp-seventh-1.0.0.tgz");
        did(Command::new("/usr/bin/curl")
            .args(["-sSf", "--noproxy", "*", "--resolve", &format!("registry.npmjs.org:{port}:127.0.0.1"), "--cacert"])
            .arg(self.certificate())
            .arg("-o")
            .arg(&fetched)
            .arg(url(&format!(":{port}"))));
        formula("cp-seventh", "CpSeventh", &url(""), &fetched, "bin.install \"run.js\" => \"cp-seventh\"");
        // Without its own formulas it would ask the network for them.
        let core = brew.join("Library/Taps/homebrew/homebrew-core");
        write(&core.join("formula_renames.json"), b"{}");
        std::fs::create_dir_all(core.join("Formula")).unwrap();
        for tap in [&tap, &core] {
            for step in [
                &["init", "-q", "."][..],
                &["add", "-A"],
                &["-c", "user.name=lab", "-c", "user.email=lab@example.invalid", "commit", "-qm", "lab"],
            ] {
                did(Command::new("/usr/bin/git").arg("-C").arg(tap).args(step));
            }
        }
    }
}

/// Runs `program`, which has to work, and returns what it says.
pub fn did(program: &mut Command) -> String {
    let done = program.output().unwrap();
    assert!(done.status.success(), "{program:?}: {}", String::from_utf8_lossy(&done.stderr));
    String::from_utf8_lossy(&done.stdout).into_owned()
}

/// Copies the file or folder `from` without copying what is in it, where the drive can do that.
pub fn copied(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    did(Command::new("/bin/cp").arg("-Rc").arg(from).arg(to));
}

/// The program `name` of whoever runs this, which is only read (never written or executed in place).
pub fn of_this_computer(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".bun/bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    let found = dirs.into_iter().find_map(|folder| folder.join(name).canonicalize().ok());
    if found.is_none() {
        println!("there is no {name} on this computer: what it installs is not looked at");
    }
    found
}

/// Copies the program `name` of this computer into `prefix`, a manager of Node with the package it is. Returns whether
/// there is one.
pub fn brought(name: &str, prefix: &Path) -> bool {
    let Some(program) = of_this_computer(name) else { return false };
    let at = prefix.join("bin").join(name);
    let package = program.ancestors().skip(2).take(1).find(|folder| folder.join("package.json").is_file());
    let Some(package) = package else {
        copied(&program, &at);
        return true;
    };
    copied(package, &prefix.join("lib/node_modules").join(name));
    let _ = std::fs::remove_file(prefix.join("lib/node_modules").join(name).join("npmrc"));
    std::fs::create_dir_all(prefix.join("bin")).unwrap();
    let within = program.strip_prefix(package).unwrap().display();
    symlink(format!("../lib/node_modules/{name}/{within}"), at).unwrap();
    true
}

/// Writes the program `path`, a script.
pub fn script(path: &Path, text: &str) {
    write(path, text.as_bytes());
    std::fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
}

/// The registry of npm on this computer, and the proxy that leads there.
struct Registry {
    program: Child,
    address: SocketAddr,
    proxy: u16,
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.program.kill().ok();
        self.program.wait().ok();
    }
}

impl Registry {
    fn start(folder: &Path, runtime: &Path) -> Self {
        let at = |name: &str| folder.join(name);
        write(&at("registry.mjs"), REGISTRY.as_bytes());
        write(&at("addon.js"), ADD_ON.as_bytes());
        did(Command::new("/usr/bin/openssl")
            .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=A registry of a test"])
            .args(["-addext", "subjectAltName=DNS:registry.npmjs.org,DNS:registry.yarnpkg.com", "-keyout"])
            .arg(at("key.pem"))
            .arg("-out")
            .arg(at("certificate.pem")));
        let mut program = Command::new(runtime)
            .args([at("registry.mjs"), at("heard"), at("unplugged"), at("key.pem"), at("certificate.pem")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        BufReader::new(program.stdout.take().unwrap()).read_line(&mut said).unwrap();
        let ports: Vec<u16> = said.split_whitespace().map(|port| port.parse().unwrap()).collect();
        Self { program, address: SocketAddr::from((Ipv4Addr::LOCALHOST, ports[0])), proxy: ports[1] }
    }
}

/// Who opens the application, and what they do in it until they quit it.
pub type Start<'a> = (&'a str, Box<dyn FnOnce(&mut Run<'_>) + 'a>);

/// Has the user of a new computer, which `sets_up` prepares with the Node of the application, do what `uses` says in
/// the application, started for them as a program of its own.
pub fn on_a_computer(name: &str, sets_up: impl FnOnce(&Computer, &Path), uses: impl FnOnce(&mut Run<'_>)) {
    on_a_computer_again_and_again(name, sets_up, vec![(SUBJECT, Box::new(uses))]);
}

/// Like [`on_a_computer`], for a scene marked `#[ignore]`: the child writes its JSON facts into `computer.folder`, and
/// `record` receives that JSON in the parent process (where `HOME` / `CODEPUPPY_PERMISSION_FACTS` stay untouched).
pub fn on_a_computer_ignored(
    name: &str,
    sets_up: impl FnOnce(&Computer, &Path),
    uses: impl FnOnce(&mut Run<'_>) -> Value,
    record: impl FnOnce(Value),
) {
    let mut parent_facts = None;
    let wrapped = |run: &mut Run<'_>| {
        let facts = uses(run);
        write(&run.computer.folder.join("permission-facts.json"), facts.to_string().as_bytes());
    };
    run_on_a_computer(
        name,
        true,
        sets_up,
        vec![(SUBJECT, Box::new(wrapped))],
        Some(&mut |folder: &Path| {
            let bytes = std::fs::read(folder.join("permission-facts.json")).unwrap();
            parent_facts = Some(serde_json::from_slice(&bytes).unwrap());
        }),
    );
    if let Some(facts) = parent_facts {
        record(facts);
    }
}

/// The same with the application opened for each of `starts`, one after the other.
pub fn on_a_computer_again_and_again(name: &str, sets_up: impl FnOnce(&Computer, &Path), starts: Vec<Start<'_>>) {
    run_on_a_computer(name, false, sets_up, starts, None);
}

fn run_on_a_computer(
    name: &str,
    ignored: bool,
    sets_up: impl FnOnce(&Computer, &Path),
    starts: Vec<Start<'_>>,
    after: Option<&mut dyn FnMut(&Path)>,
) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    if let Ok(computer) = std::env::var(CHILD) {
        return in_the_application(&serde_json::from_str(&computer).unwrap(), starts);
    }
    if std::env::var_os(CANDIDATE_APP).is_none() {
        return println!("{name} did not run: {CANDIDATE_APP} names no application");
    }
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let root = TempRoot::under(Path::new("/Users/Shared"), "installs", BuildChannel::Dev);
    std::fs::create_dir_all(root.path.join("data")).unwrap();
    let folder = root.path.canonicalize().unwrap();
    let (install, _) = engine_of(&folder);
    let runtime = runtime_of(&install);
    let platform = Platform::start();
    let gateway = Gateway::start(&platform);
    let registry = Registry::start(&folder.join("registry"), runtime);
    let computer = Computer {
        platform: platform.url.clone(),
        gateway: gateway.port(),
        script: gateway.lend(),
        registry: registry.address,
        proxy: registry.proxy,
        folder,
    };
    write(&computer.project().join("notes.txt"), b"notes\n");
    // Every home has it.
    std::fs::create_dir_all(computer.home().join("Library/Application Support")).unwrap();
    computer.shells_start_with(&[], "");
    sets_up(&computer, runtime);

    let mut program = Command::new(std::env::current_exe().unwrap());
    computer.has(&mut program).args([name, "--exact", "--nocapture", "--test-threads=1"]);
    if ignored {
        program.arg("--ignored");
    }
    let ended = program
        .env(CANDIDATE_APP, std::env::var_os(CANDIDATE_APP).unwrap())
        .env(CHILD, serde_json::to_string(&computer).unwrap())
        .process_group(0)
        .status()
        .unwrap();
    // What nobody may write could not be removed either.
    did(Command::new("/bin/chmod").args(["-R", "u+w"]).arg(&computer.folder));
    assert!(ended.success(), "{ended}");
    if let Some(after) = after {
        after(&computer.folder);
    }
}

fn in_the_application(computer: &Computer, starts: Vec<Start<'_>>) {
    computer.stands_alone();
    let (machine, mut calls) = (computer.machine(), 0);
    for (subject, uses) in starts {
        let (host, engines) = machine.start_in(Locale::ZhCn);
        let rt = window(&host, Surface::Settings);
        let mut run = Run { computer, machine: &machine, host, engines, rt, calls };
        run.is_used_by(subject);
        run.opens_the_project();
        uses(&mut run);
        let report = run.host.shutdown(Duration::from_secs(20));
        assert_eq!(report.owned_children_remaining, 0, "{report:?}");
        calls = run.calls;
    }
}

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// The application, with the user in front of it.
pub struct Run<'a> {
    pub computer: &'a Computer,
    machine: &'a Machine,
    host: DesktopHost,
    engines: Arc<ManagedEngineActivator>,
    rt: Runtime<WindowShell>,
    calls: usize,
}

/// What became of a command of the chat.
#[derive(Debug)]
pub struct Said {
    /// What each card showed the user, in their order.
    pub cards: Vec<String>,
    /// What the model reads of it.
    pub told: String,
}

impl Said {
    /// It asked `cards` times, and the model reads each of `parts`.
    #[track_caller]
    pub fn is(&self, cards: usize, parts: &[&str]) {
        assert_eq!(self.cards.len(), cards, "{self:#?}");
        let missing: Vec<_> = parts.iter().filter(|part| !self.told.contains(**part)).collect();
        assert!(missing.is_empty(), "without {missing:?}: {self:#?}");
    }

    /// Its only card names each of `folders`.
    #[track_caller]
    pub fn asked_for(&self, folders: &[PathBuf]) {
        let unnamed: Vec<_> = folders
            .iter()
            .filter(|folder| !self.cards.iter().any(|card| card.contains(folder.to_str().unwrap())))
            .collect();
        assert!(self.cards.len() == 1 && unnamed.is_empty(), "nobody read {unnamed:?}: {self:#?}");
    }

    /// Its only card says where `manager` installs `package`.
    #[track_caller]
    pub fn named(&self, manager: &str, package: &str, folder: &Path) {
        let names = format!("{manager} 会把 {package} 装到 {}", folder.display());
        assert!(self.cards.len() == 1 && self.cards[0].contains(&names), "nobody read {names:?}: {self:#?}");
    }
}

impl Run<'_> {
    /// `subject` signs in, unless they are still, after whoever is.
    fn is_used_by(&mut self, subject: &str) {
        let host = self.host.clone();
        self.wait("the start", |_| host.pending_background_jobs() == 0);
        match account_of(&self.host) {
            Some(known) if known == subject => return go_to_chat_alone(&mut self.rt),
            Some(_) => sign_out_by_menu(&mut self.rt),
            None => {}
        }
        ready_to_chat(&self.machine.world, &mut self.rt, subject);
    }

    /// The user opens their project, unless it is open since the last start.
    fn opens_the_project(&mut self) {
        const FOLDER: &str = "workspace/folder-input";
        go(&mut self.rt, Surface::Workspace);
        self.wait("the workspace", |rt| element(rt, FOLDER).is_some() || rail::lists(rt, "notes.txt"));
        if element(&self.rt, FOLDER).is_some() {
            fill(&mut self.rt, FOLDER, self.computer.project().to_str().unwrap());
            press(&mut self.rt, "workspace/open-folder");
        }
        self.wait("the folder", |rt| rail::lists(rt, "notes.txt"));
        go_to_chat_alone(&mut self.rt);
        self.choose_tier(PermissionTier::Auto);
    }

    /// The user has an extension whose connector works with `application`, and which installs the add-on of that with
    /// `words`.
    pub fn has_an_extension(&mut self, name: &str, application: &str, words: &[String]) {
        let app = json!({ "name": application, "bundle": format!("{application}.app"), "brewCask": application.to_lowercase() });
        let more = json!({ "setup": { "app": app, "addon": { "command": words } } });
        let (layout, started) = (self.machine.world.root.compose().layout, self.computer.folder.join("started"));
        let package = connector_package_with(&layout, runtime_of(&self.machine.install), name, &started, more);
        self.host.install_package(&package).unwrap();
    }

    /// Another account signs in while the application runs on, and goes on in the same chat where it can.
    pub fn goes_on_with(&mut self, subject: &str) {
        let session = self.session();
        self.is_used_by(subject);
        self.host.open_chat_session(id_of(&self.rt), Some(session)).unwrap();
        self.rt.invalidate();
        self.choose_tier(PermissionTier::Auto);
    }

    /// Ends the process of the engine, as a crash does.
    pub fn loses_the_engine(&mut self) {
        let engine = self.engines.process(EnginePurpose::Interactive).unwrap();
        did(Command::new("/bin/kill").args(["-9", &engine.pid().to_string()]));
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, Duration::from_secs(120), what, done);
    }

    fn session(&self) -> SessionId {
        self.host.chat(id_of(&self.rt)).unwrap().session.expect("the chat has its session")
    }

    fn is_idle(&self) -> bool {
        let snapshot = self.host.session_snapshot();
        let session = self.host.chat(id_of(&self.rt)).and_then(|chat| chat.session);
        let status = session.and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
        status == Some(ExecutionStatus::Idle) && self.host.pending_background_jobs() == 0
    }

    fn becomes_idle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !self.is_idle() {
            assert!(Instant::now() < deadline, "the chat goes on");
            self.host.poll_background();
            self.rt.invalidate();
            self.rt.frame(1.0 / 60.0);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn choose_tier(&mut self, tier: PermissionTier) {
        choose_tier(&mut self.rt, tier);
    }

    pub fn begins_a_chat(&mut self) {
        press(&mut self.rt, NEW_CHAT_KEY);
        self.choose_tier(PermissionTier::Auto);
    }

    /// The last request of this chat to the model.
    fn last_request(&self) -> ModelCall {
        let session = self.session();
        let mut turns = self.machine.gateway.turns();
        turns.retain(|turn| turn.session.as_deref() == Some(session.as_str()));
        turns.pop().expect("the model was asked")
    }

    /// The results of its calls, as the model was told them last.
    fn results(&self) -> Vec<String> {
        self.last_request().texts("tool")
    }

    fn told(&self) -> String {
        self.results().pop().unwrap_or_default()
    }

    /// How many installs the model knows of of which nobody knows how far they came.
    pub fn were_cut_off(&self) -> usize {
        self.results().iter().filter(|result| result.contains("was cut off, and how far it came is not known")).count()
    }

    /// Has the model call its shell with `command` on the next prompt.
    fn asks_for(&mut self, command: &str) {
        self.has_the_shell_run(&json!({ "command": command, "description": "install or use a tool" }));
    }

    fn has_the_shell_run(&mut self, input: &Value) {
        self.calls += 1;
        self.machine.gateway.calls_next(&format!("call_{}", self.calls), "shell", input);
        fill(&mut self.rt, COMPOSER, &format!("go on {}", self.calls));
    }

    /// Runs `command`, which the user allows, in the background. The engine tells the model by itself once it has
    /// ended: what it reads then.
    pub fn runs_in_the_background(&mut self, command: &str) -> String {
        self.has_the_shell_run(&json!({ "command": command, "description": "install", "background": true }));
        let [begun, ended] = ["begun", "ended"].map(|what| format!("{what} {}", self.calls));
        self.machine.gateway.says_next(&begun);
        self.machine.gateway.says_next(&ended);
        press_only(&mut self.rt, "conversation/send");
        self.wait("the card", |rt| element(rt, &card(ONCE)).is_some());
        self.is_about_this_computer(&self.card());
        press(&mut self.rt, &card(ONCE));
        self.wait(&ended, |rt| shows(rt, &ended));
        self.becomes_idle();
        let told = self.last_request().texts("user").pop().unwrap_or_default();
        println!("{command}\n  in the background, told: {}", told.trim_end().replace('\n', "\n  | "));
        told
    }

    /// Runs `command` in the chat and answers each card of it with `answer`.
    pub fn command(&mut self, command: &str, answer: &str) -> Said {
        let asks = |rt: &Runtime<WindowShell>| element(rt, &card(ONCE)).is_some();
        self.asks_for(command);
        let reply = format!("answer {}", self.calls);
        self.machine.gateway.says_next(&reply);
        press_only(&mut self.rt, "conversation/send");
        let mut cards = Vec::new();
        loop {
            self.wait(&reply, |rt| shows(rt, &reply) || asks(rt));
            if !asks(&self.rt) {
                break;
            }
            cards.push(self.card());
            self.is_about_this_computer(cards.last().unwrap());
            press(&mut self.rt, &card(answer));
            self.wait("the answer to the card", |rt| !asks(rt));
            if answer == DENY {
                // A no is the end of the turn. What the model is told of it goes with the next prompt.
                self.becomes_idle();
                assert!(!shows(&self.rt, &reply), "the chat goes on after the user said no");
                fill(&mut self.rt, COMPOSER, "and now?");
                press_only(&mut self.rt, "conversation/send");
                self.wait(&reply, |rt| shows(rt, &reply));
                break;
            }
        }
        self.becomes_idle();
        let said = Said { cards, told: self.told() };
        println!("{command}\n  {} cards, told: {}", said.cards.len(), said.told.trim_end().replace('\n', "\n  | "));
        said
    }

    /// Nobody allows what a card names among the folders of whoever runs this.
    fn is_about_this_computer(&self, card: &str) {
        assert_eq!(self.computer.leads_out(card), None, "it leaves the computer of the test: {card}");
    }

    /// The user opened the project themselves, so nobody asks for it, by whichever name a command calls it (4-01 of the
    /// review of inherited behaviour).
    pub fn writes_in_the_project(&mut self) {
        let project = self.computer.project();
        self.command(&format!("touch begun && touch '{}'", project.join("again").display()), DENY).is(0, &[]);
        assert!(["begun", "again"].iter().all(|name| project.join(name).is_file()));
    }

    /// Runs `command`, which the user allows, until `goes`, a process of it, is there and `ends` ends it. Nothing of it
    /// is left.
    pub fn breaks_off(&mut self, command: &str, goes: &str, ends: impl FnOnce(&mut Self)) {
        let runs = || Command::new("/usr/bin/pgrep").args(["-f", goes]).output().unwrap().status.success();
        self.asks_for(command);
        press_only(&mut self.rt, "conversation/send");
        self.wait("the card", |rt| element(rt, &card(ONCE)).is_some());
        self.is_about_this_computer(&self.card());
        press(&mut self.rt, &card(ONCE));
        self.wait(goes, |_| runs());
        ends(self);
        self.wait("the end of it", |_| !runs());
    }

    /// Runs `command`, which the user allows and stops once the process `until` is there.
    pub fn stops(&mut self, command: &str, until: &str) {
        self.breaks_off(command, until, |run| press_only(&mut run.rt, "conversation/stop"));
        self.becomes_idle();
    }

    /// What the card on the screen shows.
    fn card(&self) -> String {
        reads(&self.rt, APPROVAL).unwrap_or_default()
    }

    /// Runs `command`, whose card two windows show. The first allows it once, and before that has got through the
    /// second allows it for good. Returns what the model reads.
    pub fn is_answered_twice(&mut self, command: &str) -> String {
        let mut second = window(&self.host, Surface::Conversation);
        self.asks_for(command);
        let reply = format!("answer {}", self.calls);
        self.machine.gateway.says_next(&reply);
        press_only(&mut self.rt, "conversation/send");
        self.wait("the card", |rt| element(rt, &card(ONCE)).is_some());
        self.is_about_this_computer(&self.card());
        let windows = [id_of(&self.rt), id_of(&second)];
        self.host.open_chat_session(windows[1], Some(self.session())).unwrap();
        until(&mut second, "the card in the other window", |rt| element(rt, &card(ALWAYS)).is_some());
        let answers = |answer| FeatureAction::AnswerApproval(answer);
        self.host.conversation_action(windows[0], answers(ApprovalAnswer::AllowOnce)).unwrap();
        let late = self.host.conversation_action(windows[1], answers(ApprovalAnswer::AllowAlways));
        println!("the second answer: {late:?}");
        self.wait(&reply, |rt| shows(rt, &reply));
        self.becomes_idle();
        self.host.close_window(windows[1]);
        let told = self.told();
        println!("{command}\n  two answers, told: {}", told.trim_end().replace('\n', "\n  | "));
        told
    }

    /// Whether `line` works in a new terminal of the application.
    pub fn works_in_a_terminal(&self, line: &str) -> bool {
        let mut rt = window(&self.host, Surface::Workspace);
        rail::turn_to(&mut rt, WorkspaceTab::Terminal);
        press(&mut rt, "workspace/terminal-new");
        let is_there = |rt: &Runtime<WindowShell>| focused(rt).as_deref() == Some(TERMINAL_SCREEN_KEY);
        until(&mut rt, "the terminal", |rt| is_there(rt) && !screen(rt).is_empty());
        type_text(&mut rt, &format!("{line}; echo ended=$?."));
        key(&mut rt, Key::Enter, Mods::NONE);
        let ended = |rt: &Runtime<WindowShell>| {
            let output = screen(rt);
            let mut said = output.lines().filter_map(|line| line.trim().strip_prefix("ended="));
            said.find(|said| !said.contains('$')).map(|said| said.trim_end_matches('.').to_owned())
        };
        until_within(&mut rt, ENGINE_PATIENCE, line, |rt| ended(rt).is_some());
        let works = ended(&rt).as_deref() == Some("0");
        self.host.close_window(id_of(&rt));
        works
    }

    /// `program` answers to its name in the next command, another chat, the terminal of the application and that of the
    /// user, and nobody is asked for it.
    #[track_caller]
    pub fn everybody_finds(&mut self, program: &str) {
        let version = format!("{program} 1.0.0");
        self.command(program, DENY).is(0, &[&version]);
        assert!(self.works_in_a_terminal(program), "the terminal of the application does not find {program}");
        assert_eq!(self.computer.own(program), (0, format!("{version}\n")));
        self.begins_a_chat();
        self.command(program, DENY).is(0, &[&version]);
    }
}

#[test]
fn what_leads_to_whoever_runs_this_is_found_and_what_is_of_this_computer_is_not() {
    let computer = Computer {
        folder: PathBuf::from("/Users/Shared/cp-test"),
        platform: String::new(),
        gateway: 0,
        script: String::new(),
        registry: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        proxy: 0,
    };
    let own =
        "HOME=/Users/Shared/cp-test/home\nPATH=/Users/Shared/cp-test/brew/bin:/usr/bin:/bin\nTMPDIR=/var/folders/x/T/";
    assert_eq!(computer.leads_out(own), None);
    for foreign in ["BUN_INSTALL=/Users/somebody/.bun", "prefix = /opt/homebrew", "PATH=/usr/bin:/usr/local/bin"] {
        assert_eq!(computer.leads_out(&format!("{own}\n{foreign}")), Some(foreign));
    }
}
