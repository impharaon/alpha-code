//! What a user has in their hands after they allowed an installation (U-38): the program is where their own terminal
//! puts it, and the next command, another chat, the terminal of the application and their own find it by its name.
//!
//! The package managers are real ones, copied from this computer into a home of the test, and so is everything between
//! the chat and them. Only what they fetch from is made here: a registry of npm and a tap of Homebrew. It takes the
//! packaged application (`CODEPUPPY_CANDIDATE_APP`), as an engine from its sources enters no fence.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/home.rs"]
mod home;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/sockets.rs"]
mod sockets;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::fs::Permissions;
use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use candidate::*;
use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::Locale;
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use entrypoints::*;
use feature_conversation::{COMPOSER, TIER_BUTTON};
use feature_workspace::{TERMINAL_SCREEN_KEY, WorkspaceTab};
use production::CountingKeys;
use serde::{Deserialize, Serialize};
use serde_json::json;
use support::*;

/// What the application is started with, which is this program once more.
const CHILD: &str = "CODEPUPPY_INSTALLS_CHILD";
const SUBJECT: &str = "acct_installs";
const REGISTRY: &str = include_str!("../support/registry.mjs");
/// What an application has that is opened from its folder. Nothing of whoever runs this is on it.
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// The parts of a card.
const ONCE: &str = "allow-once";
const ALWAYS: &str = "allow-always";
const DENY: &str = "deny";

/// The computer of the user of one test.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Computer {
    /// Everything lies in it. It is no temporary folder: those are open in every fence.
    folder: PathBuf,
    platform: String,
    gateway: u16,
    script: String,
    registry: SocketAddr,
    /// The proxy the user reaches the registry through.
    proxy: u16,
}

impl Computer {
    fn home(&self) -> PathBuf {
        self.folder.join("home")
    }

    fn project(&self) -> PathBuf {
        self.home().join("work")
    }

    fn brew(&self) -> PathBuf {
        self.folder.join("brew")
    }

    fn certificate(&self) -> PathBuf {
        self.folder.join("registry/certificate.pem")
    }

    /// Takes the registry off the network, or puts it back.
    fn unplug(&self, is_off: bool) {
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

    /// `program` as this user starts it.
    fn has<'a>(&self, program: &'a mut Command) -> &'a mut Command {
        home::live_in(program, &self.home())
            .env("PATH", SYSTEM_PATH)
            .env("SHELL", "/bin/zsh")
            .env("NODE_EXTRA_CA_CERTS", self.certificate())
            .env("HTTPS_PROXY", format!("http://127.0.0.1:{}", self.proxy))
            .stdin(Stdio::null())
    }

    /// What `line` says in a terminal of the user, outside of the application, and how it ends.
    fn own(&self, line: &str) -> (i32, String) {
        let mut shell = Command::new("/bin/zsh");
        let shell =
            self.has(shell.env_clear()).env("USER", std::env::var("USER").unwrap()).env("TERM", "xterm-256color");
        let done = shell.args(["-il", "-c", &format!("({line}) 2>&1")]).current_dir(self.project()).output().unwrap();
        (done.status.code().unwrap_or(-1), String::from_utf8_lossy(&done.stdout).into_owned())
    }

    /// Has every shell of the user start with `path` before what the system has, and with `more`.
    fn shells_start_with(&self, path: &[PathBuf], more: &str) {
        let path: String = path.iter().map(|folder| format!("{}:", folder.display())).collect();
        let trusted = self.certificate();
        let text =
            format!("{more}\nexport NODE_EXTRA_CA_CERTS='{}'\nexport PATH='{path}{SYSTEM_PATH}'\n", trusted.display());
        write(&self.home().join(".zprofile"), text.as_bytes());
        write(&self.home().join(".zshrc"), b"");
    }

    /// Node and npm in `prefix`, as Node itself is delivered.
    fn node_in(&self, prefix: &Path, runtime: &Path) {
        let bin = prefix.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(prefix.join("lib/node_modules")).unwrap();
        copied(runtime, &bin.join("node"));
        copied(&npm_of_this_computer(), &prefix.join("lib/node_modules/npm"));
        for (name, program) in [("npm", "npm-cli.js"), ("npx", "npx-cli.js")] {
            symlink(format!("../lib/node_modules/npm/bin/{program}"), bin.join(name)).unwrap();
        }
    }

    /// What the user wrote into the file npm is configured with.
    fn npm_is_told(&self, lines: &str) {
        let text = format!("fetch-retries=0\nupdate-notifier=false\n{lines}\n");
        write(&self.home().join(".npmrc"), text.as_bytes());
    }

    /// A Homebrew in a folder of its own, with a tap of formulas made for this, one that does not build and one that
    /// does not end among them.
    fn homebrew(&self) {
        let (brew, ours) = (self.brew(), PathBuf::from("/opt/homebrew"));
        for folder in ["bin", "Cellar", "opt", "Library/Taps/cp"] {
            std::fs::create_dir_all(brew.join(folder)).unwrap();
        }
        for part in [".git", "Library/Homebrew", "bin/brew"] {
            copied(&ours.join(part), &brew.join(part));
        }
        let quiet = ["AUTO_UPDATE", "ANALYTICS", "INSTALL_CLEANUP", "ENV_HINTS", "INSTALL_FROM_API"];
        let quiet: String = quiet.iter().map(|what| format!("HOMEBREW_NO_{what}=1\n")).collect();
        write(&self.home().join(".homebrew/brew.env"), quiet.as_bytes());
        let tap = brew.join("Library/Taps/cp/homebrew-lab");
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
            write(&program, format!("#!/bin/sh\necho \"{name} 1.0.0\"\n").as_bytes());
            std::fs::set_permissions(&program, Permissions::from_mode(0o755)).unwrap();
            let archive = sources.join(format!("{name}-1.0.0.tar.gz"));
            did(Command::new("/usr/bin/tar")
                .arg("-C")
                .arg(&sources)
                .arg("-czf")
                .arg(&archive)
                .arg(format!("{name}-1.0.0")));
            let sum = did(Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(&archive));
            let formula = format!(
                "class {class} < Formula\n  desc \"Made for a test\"\n  homepage \"https://example.com\"\n  url \"file://{}\"\n  \
                 sha256 \"{}\"\n  license \"MIT\"\n  def install\n    {builds}\n  end\nend\n",
                archive.display(),
                sum.split_whitespace().next().unwrap(),
            );
            write(&tap.join(format!("Formula/{name}.rb")), formula.as_bytes());
        }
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
fn did(program: &mut Command) -> String {
    let done = program.output().unwrap();
    assert!(done.status.success(), "{program:?}: {}", String::from_utf8_lossy(&done.stderr));
    String::from_utf8_lossy(&done.stdout).into_owned()
}

/// Copies the file or folder `from` without copying what is in it, where the drive can do that.
fn copied(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    did(Command::new("/bin/cp").arg("-Rc").arg(from).arg(to));
}

/// The npm of whoever runs this, which is only read.
fn npm_of_this_computer() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).find_map(|folder| folder.join("npm").canonicalize().ok());
    let found = found.expect("this needs an `npm` on the PATH, which it copies");
    let own = found.ancestors().find(|folder| folder.join("package.json").is_file());
    own.expect("npm lies in a package of its own").to_path_buf()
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
        did(Command::new("/usr/bin/openssl")
            .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=A registry of a test"])
            .args(["-addext", "subjectAltName=DNS:registry.npmjs.org", "-keyout"])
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

/// Has the user of a new computer, which `sets_up` prepares with the Node of the application, do what `uses` says in
/// the application, started for them as a program of its own.
fn on_a_computer(name: &str, sets_up: impl FnOnce(&Computer, &Path), uses: impl FnOnce(&mut Run<'_>)) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    if let Ok(computer) = std::env::var(CHILD) {
        return in_the_application(&serde_json::from_str(&computer).unwrap(), uses);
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
    sets_up(&computer, runtime);

    let mut program = Command::new(std::env::current_exe().unwrap());
    let ended = computer
        .has(&mut program)
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, serde_json::to_string(&computer).unwrap())
        .process_group(0)
        .status()
        .unwrap();
    // What nobody may write could not be removed either.
    did(Command::new("/bin/chmod").args(["-R", "u+w"]).arg(&computer.folder));
    assert!(ended.success(), "{ended}");
}

fn in_the_application(computer: &Computer, uses: impl FnOnce(&mut Run<'_>)) {
    let machine = computer.machine();
    let (host, _engines) = machine.start_in(Locale::ZhCn);
    let mut rt = window(&host, Surface::Settings);
    ready_to_chat(&machine.world, &mut rt, SUBJECT);
    let mut run = Run { computer, machine: &machine, host, rt, calls: 0 };
    go(&mut run.rt, Surface::Workspace);
    fill(&mut run.rt, "workspace/folder-input", computer.project().to_str().unwrap());
    press(&mut run.rt, "workspace/open-folder");
    run.wait("the folder", |rt| rail::lists(rt, "notes.txt"));
    go(&mut run.rt, Surface::Conversation);
    run.choose_tier(PermissionTier::Auto);
    uses(&mut run);
    let report = run.host.shutdown(Duration::from_secs(20));
    assert_eq!(report.owned_children_remaining, 0, "{report:?}");
}

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// The application, with the user in front of it.
struct Run<'a> {
    computer: &'a Computer,
    machine: &'a Machine,
    host: DesktopHost,
    rt: Runtime<WindowShell>,
    calls: usize,
}

/// What became of a command of the chat.
#[derive(Debug)]
struct Said {
    /// What each card showed the user, in their order.
    cards: Vec<String>,
    /// What the model reads of it.
    told: String,
}

impl Said {
    /// It asked `cards` times, and the model reads each of `parts`.
    #[track_caller]
    fn is(&self, cards: usize, parts: &[&str]) {
        assert_eq!(self.cards.len(), cards, "{self:#?}");
        let missing: Vec<_> = parts.iter().filter(|part| !self.told.contains(**part)).collect();
        assert!(missing.is_empty(), "without {missing:?}: {self:#?}");
    }

    /// Its only card says where `manager` installs `package`.
    #[track_caller]
    fn named(&self, manager: &str, package: &str, folder: &Path) {
        let names = format!("{manager} 会把 {package} 装到 {}", folder.display());
        assert!(self.cards.len() == 1 && self.cards[0].contains(&names), "nobody read {names:?}: {self:#?}");
    }
}

impl Run<'_> {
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

    fn choose_tier(&mut self, tier: PermissionTier) {
        let choice = match tier {
            PermissionTier::ReadOnly => "conversation/tier-read-only",
            PermissionTier::Ask => "conversation/tier-ask",
            PermissionTier::Auto => "conversation/tier-auto",
            PermissionTier::FullUnsandboxed => "conversation/tier-unsandboxed",
        };
        press(&mut self.rt, TIER_BUTTON);
        press(&mut self.rt, choice);
    }

    fn begins_a_chat(&mut self) {
        press(&mut self.rt, "conversation/new");
        self.choose_tier(PermissionTier::Auto);
    }

    fn told(&self) -> String {
        let (session, turns) = (self.session(), self.machine.gateway.turns());
        let last = turns.iter().rfind(|turn| turn.session.as_deref() == Some(session.as_str())).unwrap();
        last.texts("tool").pop().unwrap_or_default()
    }

    /// Has the model call its shell with `command` on the next prompt.
    fn asks_for(&mut self, command: &str) {
        self.calls += 1;
        let input = json!({ "command": command, "description": "install or use a tool" });
        self.machine.gateway.calls_next(&format!("call_{}", self.calls), "shell", &input);
        fill(&mut self.rt, COMPOSER, &format!("go on {}", self.calls));
    }

    /// Runs `command` in the chat and answers each card of it with `answer`.
    fn command(&mut self, command: &str, answer: &str) -> Said {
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
            let shown = drawn(&self.rt).into_iter().filter(|(key, _)| key.contains("approval"));
            cards.push(shown.map(|(_, text)| text).collect::<Vec<_>>().join("\n"));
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

    /// Runs `command`, which the user allows and stops once the process `until` is there. Nothing of it is left.
    fn stops(&mut self, command: &str, until: &str) {
        let runs = || Command::new("/usr/bin/pgrep").args(["-f", until]).output().unwrap().status.success();
        self.asks_for(command);
        press_only(&mut self.rt, "conversation/send");
        self.wait("the card", |rt| element(rt, &card(ONCE)).is_some());
        press(&mut self.rt, &card(ONCE));
        self.wait(until, |_| runs());
        press_only(&mut self.rt, "conversation/stop");
        self.wait("the end of it", |_| !runs());
        self.becomes_idle();
    }

    /// Whether `line` works in a new terminal of the application.
    fn works_in_a_terminal(&self, line: &str) -> bool {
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
    fn everybody_finds(&mut self, program: &str) {
        let version = format!("{program} 1.0.0");
        self.command(program, DENY).is(0, &[&version]);
        assert!(self.works_in_a_terminal(program), "the terminal of the application does not find {program}");
        assert_eq!(self.computer.own(program), (0, format!("{version}\n")));
        self.begins_a_chat();
        self.command(program, DENY).is(0, &[&version]);
    }
}

/// The user told npm of a folder of their own, which is not there yet.
#[test]
fn what_npm_installs_is_where_the_user_keeps_it_and_answers_to_its_name() {
    const NAME: &str = "what_npm_installs_is_where_the_user_keeps_it_and_answers_to_its_name";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told(&format!("prefix={}/npm", tools.display()));
        computer.shells_start_with(&[tools.join("npm/bin"), tools.join("node/bin")], "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let computer = run.computer;
        let npm = computer.home().join("tools/npm");
        // One card names it, and it works the first time.
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.named("npm", "cp-tiny", &npm);
        said.is(1, &["cp-tiny: ready, call it by its name."]);
        run.everybody_finds("cp-tiny");
        // A package with a page for the manual, as many a tool has one.
        let said = run.command("npm i -g cp-manual", ONCE);
        said.is(1, &["cp-manual: ready"]);
        assert!(npm.join("share/man/man1/tool.1").exists(), "nobody can read its page");
        // What was opened was open for that alone.
        let planted = npm.join("bin/planted");
        run.command(&format!("touch '{}'", planted.display()), DENY);
        assert!(!planted.exists(), "any command writes where npm installs");

        // The folder of the project itself may still be asked for, once (4-01 of the review of inherited behaviour).
        let begun = format!("touch '{}'", computer.project().join("begun").display());
        assert!(run.command(&begun, ONCE).cards.iter().all(|card| card.contains("/work/*")));
        // What the project alone needs, and what runs once, asks nobody.
        run.command("npm install cp-local && npx cp-local", DENY).is(0, &["cp-local 1.0.0"]);
        run.command("npx -y cp-once", DENY).is(0, &["cp-once 1.0.0"]);

        // Off the network it says so, and the same again needs nobody's word and no restart.
        computer.unplug(true);
        run.command("npm i -g cp-other", ONCE).is(1, &["npm error", "No new program is there."]);
        computer.unplug(false);
        run.command("npm i -g cp-other", DENY).is(0, &["cp-other: ready"]);
        // Once it worked, that word is used up.
        run.command("npm i -g cp-other", ONCE).is(1, &["cp-other: ready"]);

        // A script of the package that fails, and a name nobody knows: the reason is that of npm.
        run.command("npm i -g cp-broken", ONCE).is(1, &["there is no compiler on this computer"]);
        run.command("npm i -g cp-broken", DENY).is(0, &["there is no compiler on this computer"]);
        run.command("npm i -g cp-unknown", ONCE).is(1, &["404"]);

        // For good is for good, however the same is spelled, and the program may follow.
        run.command("npm i -g cp-third", ALWAYS).is(1, &["cp-third: ready"]);
        run.command("npm install --global cp-third", DENY).is(0, &["cp-third: ready"]);
        run.command("npm i -g cp-third && cp-third", DENY).is(0, &["cp-third 1.0.0", "cp-third: ready"]);
        // It is for that package alone.
        run.command("npm i -g cp-fourth", DENY);
        assert!(!npm.join("bin/cp-fourth").exists(), "nobody agreed to that one");

        // Stopped in the middle, it leaves nothing that stands in the way.
        run.stops("npm i -g cp-stays", "sleep 86123");
        run.command("npm i -g cp-fifth cp-sixth", ONCE).is(1, &["cp-fifth: ready", "cp-sixth: ready"]);
    });
}

/// The user told npm of its folder by a variable, which a shell of theirs sets.
#[test]
fn npm_installs_where_the_variables_of_the_user_say() {
    const NAME: &str = "npm_installs_where_the_variables_of_the_user_say";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told("");
        let told = format!("export NPM_CONFIG_PREFIX='{}/npm'", tools.display());
        computer.shells_start_with(&[tools.join("npm/bin"), tools.join("node/bin")], &told);
    };
    on_a_computer(NAME, sets_up, |run| {
        let npm = run.computer.home().join("tools/npm");
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.named("npm", "cp-tiny", &npm);
        said.is(1, &["cp-tiny: ready"]);
        run.everybody_finds("cp-tiny");
    });
}

/// The folder of the programs is on no `PATH` of the user, or a program of the same name comes before.
#[test]
fn a_program_that_does_not_answer_to_its_name_is_told_with_its_path() {
    const NAME: &str = "a_program_that_does_not_answer_to_its_name_is_told_with_its_path";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told(&format!("prefix={}/npm", tools.display()));
        let other = tools.join("mine/cp-other");
        write(&other, b"#!/bin/sh\necho mine\n");
        std::fs::set_permissions(&other, Permissions::from_mode(0o755)).unwrap();
        computer.shells_start_with(&[tools.join("mine"), tools.join("node/bin")], "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let tools = run.computer.home().join("tools");
        let path = |name: &str| tools.join("npm/bin").join(name).display().to_string();
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.is(1, &["cp-tiny: this folder is not on the user's PATH", &path("cp-tiny")]);
        assert_eq!(run.computer.own("command -v cp-tiny").0, 1);
        // The chat finds it all the same.
        run.command("cp-tiny", DENY).is(0, &["cp-tiny 1.0.0"]);

        let mine = tools.join("mine/cp-other").display().to_string();
        let said = run.command("npm i -g cp-other", ONCE);
        said.is(1, &["cp-other: its name calls another program", &mine, &path("cp-other")]);
    });
}

/// The folder belongs to somebody else, as `/usr/local` often does.
#[test]
fn nobody_is_asked_to_open_a_folder_they_may_not_write() {
    const NAME: &str = "nobody_is_asked_to_open_a_folder_they_may_not_write";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let closed = computer.folder.join("closed");
        computer.node_in(&closed, runtime);
        computer.npm_is_told("");
        for folder in ["bin", "lib/node_modules"] {
            std::fs::set_permissions(closed.join(folder), Permissions::from_mode(0o555)).unwrap();
        }
        computer.shells_start_with(&[closed.join("bin")], "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let closed = run.computer.folder.join("closed");
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.named("npm", "cp-tiny", &closed);
        assert!(said.cards[0].contains("你的账号不能写入那里"), "{said:#?}");
        said.is(1, &["The user's account may not write to this folder."]);
        assert!(!said.told.contains("writable now"), "{said:#?}");
    });
}

/// What Homebrew installs, and what the npm of its Node does.
#[test]
fn a_program_from_homebrew_answers_to_its_name() {
    const NAME: &str = "a_program_from_homebrew_answers_to_its_name";
    const MIRROR: &str = "https://mirror.example.invalid/bottles";
    let sets_up = |computer: &Computer, runtime: &Path| {
        computer.homebrew();
        computer.node_in(&computer.brew(), runtime);
        computer.npm_is_told("");
        computer.shells_start_with(&[computer.brew().join("bin")], &format!("export HOMEBREW_BOTTLE_DOMAIN={MIRROR}"));
    };
    on_a_computer(NAME, sets_up, |run| {
        let brew = run.computer.brew();
        let said = run.command("brew install cp/lab/cp-tiny", ONCE);
        said.named("brew", "cp/lab/cp-tiny", &brew);
        said.is(1, &["cp-tiny: ready, call it by its name."]);
        run.everybody_finds("cp-tiny");
        // It fetches from where the user's own does.
        run.command("brew config", DENY).is(0, &[MIRROR]);

        run.command("brew install cp/lab/cp-broken", ONCE).is(1, &["there is no compiler on this computer"]);
        run.command("brew install cp/lab/cp-broken", DENY).is(0, &["there is no compiler on this computer"]);
        run.stops("brew install cp/lab/cp-stays", "sleep 86123");

        // Written so that nobody but the shell can run it, it cannot install. That is said, with what does.
        let hidden = "if ! command -v cp-fifth; then brew install cp/lab/cp-fifth; fi";
        run.command(hidden, ONCE).is(1, &["brew stayed in the sandbox", "as a command of its own"]);
        assert!(!brew.join("bin/cp-fifth").exists());
        run.command("brew install cp/lab/cp-fifth", DENY).is(0, &["cp-fifth: ready"]);
        // What the user refuses is another thing: nothing runs, and that is the reason.
        let said = run.command("brew install cp/lab/cp-sixth", DENY);
        assert!(!brew.join("bin/cp-sixth").exists() && !said.told.contains("stayed in the sandbox"), "{said:#?}");
        said.is(1, &["The user declined this tool call"]);

        let said = run.command("npm i -g cp-manual", ONCE);
        said.named("npm", "cp-manual", &brew);
        said.is(1, &["cp-manual: ready"]);
        // The next one still runs outside the fence, where alone it can, also in the middle of a line.
        let line = "cd /tmp && brew install \"cp/lab/cp-other\" 2>&1 | tail -3; cp-other";
        run.command(line, ONCE).is(1, &["cp-other 1.0.0", "cp-other: ready"]);
        assert_eq!(run.computer.own("cp-other && cp-manual").1, "cp-other 1.0.0\ncp-manual 1.0.0\n");
        // What else brew does with packages asks nobody.
        run.command("brew upgrade cp/lab/cp-tiny && brew uninstall cp-tiny", DENY).is(0, &["Uninstalling"]);
        assert_eq!(run.computer.own("command -v cp-tiny").0, 1);
    });
}
