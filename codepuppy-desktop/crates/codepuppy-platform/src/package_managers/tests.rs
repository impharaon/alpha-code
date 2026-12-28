//! With the helper of the application, built here from its source, and a stand-in for brew in a folder of each test.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::thread;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
use codepuppy_permissions::free_writes::OpenPlace;
use codepuppy_permissions::installs::DeclaredAddon;

use super::*;
use crate::proxy::{
    DirectDialer, EgressDecision, EgressDecisionPort, EgressDenyReason, EgressProxyHost, EgressRequestContext,
    EgressServerLimits, EgressTarget, LoopbackEgressServer, ProxyFence,
};

const SOURCE: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../../packages/ext/native/codepuppy-fence/package_manager_helper.m");
/// Long for a program of the test, short enough to wait for.
const LONG: Duration = Duration::from_secs(20);
/// Says where and with what it runs, then its input, and ends with 7.
const TELLS: &str = r#"#!/bin/sh
echo "args $*"
echo "cwd $PWD"
echo "set ${SET-none} ${HTTPS_PROXY-none} $NO_PROXY ${BASH_ENV-none} ${DROPPED-none} ${LC_X-none}"
/bin/cat
echo complaint >&2
exit 7
"#;
/// Cannot be asked to end, and neither can what it started.
const STAYS: &str = r#"#!/bin/sh
trap '' TERM
(trap '' TERM; while :; do /bin/sleep 0.1; done) &
echo "$$ $!"
while :; do /bin/sleep 0.1; done
"#;

struct Nobody;

impl EgressDecisionPort for Nobody {
    fn decide(&self, _context: &EgressRequestContext, _target: &EgressTarget) -> EgressDecision {
        EgressDecision::Deny { reason: EgressDenyReason::ApprovalUnavailable }
    }
}

/// A folder of `test`'s own.
fn folder(test: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("cp-package-managers-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    fs::canonicalize(folder).unwrap()
}

/// The helper, signed as `scripts/build-package-manager-helper.ts` signs it for this computer.
fn helper() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let helper = folder("helper").join("codepuppy-package-manager");
        let built = helper.to_str().unwrap();
        let signed = ["--force", "--sign", "-", "--identifier", "app.codepuppy.package-manager"];
        for (tool, args) in [
            ("clang", ["-O2", "-fobjc-arc", "-framework", "Foundation", SOURCE, "-o", built].to_vec()),
            ("codesign", [&signed[..], &["--options", "runtime,restrict,kill", built]].concat()),
        ] {
            assert!(Command::new(tool).args(args).status().unwrap().success(), "{tool}");
        }
        helper
    })
}

fn program(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A prefix like that of Homebrew, whose brew is `text`.
fn homebrew(prefix: &Path, text: &str) -> HomebrewInstallation {
    program(&prefix.join("Homebrew/bin/brew"), text);
    fs::create_dir_all(prefix.join("Homebrew/Library/Homebrew")).unwrap();
    fs::write(prefix.join("Homebrew/Library/Homebrew/brew.sh"), "").unwrap();
    fs::create_dir_all(prefix.join("Cellar")).unwrap();
    fs::create_dir_all(prefix.join("bin")).unwrap();
    symlink("../Homebrew/bin/brew", prefix.join("bin/brew")).unwrap();
    HomebrewInstallation::read(prefix).unwrap()
}

fn variables(all: &[(&str, &str)]) -> Variables {
    all.iter().map(|(name, value)| (name.into(), value.into())).collect()
}

/// The proxy of an application, and one engine behind it.
struct Bench {
    folder: PathBuf,
    server: LoopbackEgressServer,
    proxy: Arc<EgressProxyHost>,
    installation: HomebrewInstallation,
}

impl Bench {
    fn new(test: &str, brew: &str) -> Self {
        let folder = folder(test);
        let fence = ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
        let proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence));
        let limits = EgressServerLimits::default();
        let server = LoopbackEgressServer::start(
            Arc::clone(&proxy),
            Arc::new(Nobody),
            Arc::new(DirectDialer::default()),
            limits,
        )
        .unwrap();
        let installation = homebrew(&folder.join("prefix"), brew);
        Self { folder, server, proxy, installation }
    }

    fn engine(&self) -> EnginePackageManagers {
        self.engine_finding("/usr/bin:/bin")
    }

    /// An engine whose programs are looked for in `path`.
    fn engine_finding(&self, path: &str) -> EnginePackageManagers {
        self.engine_with(path, None)
    }

    /// The same of an application that brings `addons`.
    fn engine_with(&self, path: &str, addons: Option<AddonRunners>) -> EnginePackageManagers {
        self.engine_of(&[("PATH", path), ("SET", "engine"), ("DROPPED", "yes"), ("BASH_ENV", "/x")], addons)
    }

    /// The engine of a user whose shells have `told`, in an application that brings `addons`.
    fn engine_of(&self, told: &[(&str, &str)], addons: Option<AddonRunners>) -> EnginePackageManagers {
        let proxy = || {
            let url = Redacted::new(String::from("http://127.0.0.1:9"));
            Ok(Some(UserProxy { url, bypass: vec![String::from("intranet.example")] }))
        };
        self.engine_behind(proxy, told, addons)
    }

    /// The same behind `proxy`.
    fn engine_behind(
        &self,
        user_proxy: fn() -> Result<Option<UserProxy>, ProxyUnread>,
        told: &[(&str, &str)],
        addons: Option<AddonRunners>,
    ) -> EnginePackageManagers {
        let path = told.iter().find(|(name, _)| *name == "PATH").map_or("", |(_, path)| *path);
        let setup = PackageManagerSetup {
            helper: helper().to_path_buf(),
            port: self.server.port(),
            installations: vec![self.installation.clone()],
            variables: variables(told),
            own_variables: variables(&[("PATH", path), ("SET", "user")]),
            user_proxy,
            addons: Arc::new(move || addons.clone()),
        };
        self.proxy.package_managers().open(setup).unwrap()
    }

    fn command(&self, program: &str, argv: &[&str]) -> PlannedCommand {
        PlannedCommand {
            node_id: String::new(),
            kind: PlannedKind::Homebrew,
            program: program.to_owned(),
            argv: argv.iter().map(|word| (*word).to_owned()).collect(),
            cwd: self.folder.clone(),
            assignments: Vec::new(),
            unset: Vec::new(),
        }
    }

    /// Runs a `brew` that stays until its shell is bound and it has started; the shell, and the two processes of it.
    fn staying(&self, engine: &EnginePackageManagers) -> (PackageLease, Child, [String; 2]) {
        let lease = ask(engine, self.command("brew", &["fetch"])).unwrap();
        let mut shell = shell(&lease, &proof(&lease, 0), &["brew", "fetch"]);
        assert!(engine.bind(&lease.execution_id, shell.id()));
        let mut said = [0_u8; 64];
        let count = shell.stdout.as_mut().unwrap().read(&mut said).unwrap();
        let said = String::from_utf8_lossy(&said[..count]).trim().to_owned();
        let (leader, child) = said.split_once(' ').unwrap();
        (lease, shell, [leader.to_owned(), child.to_owned()])
    }
}

/// Asks as the engine does for a shell that takes the variables of `command` away and runs it, which the user
/// agreed to.
fn ask(engine: &EnginePackageManagers, command: PlannedCommand) -> io::Result<PackageLease> {
    ask_where(engine, command, &[], &|_| false)
}

fn ask_where(
    engine: &EnginePackageManagers,
    mut command: PlannedCommand,
    declared: &[Vec<String>],
    is_open: &dyn Fn(&Path) -> bool,
) -> io::Result<PackageLease> {
    let taken = command.unset.iter().map(|name| format!("unset {name}; "));
    let given = command.assignments.iter().map(|Assignment { name, value }| format!("{name}='{value}' "));
    let before: String = taken.chain(given).collect();
    let words = [std::slice::from_ref(&command.program), &command.argv].concat();
    command.node_id = format!("node-{}", before.len());
    let cwd = command.cwd.clone();
    let text = format!("{before}'{}'", words.join("' '"));
    let declared = declared.iter().map(|words| DeclaredAddon { command: words.clone(), ..DeclaredAddon::default() });
    let declared = &declared.collect::<Vec<_>>();
    let asked = ShellCommand { text: &text, shell: "/bin/sh", cwd: &cwd, approved: &[words], declared, is_open };
    take(engine, &asked, command)
}

fn take(engine: &EnginePackageManagers, asked: &ShellCommand<'_>, command: PlannedCommand) -> io::Result<PackageLease> {
    engine.authorize(engine.taken(asked, vec![command]), Vec::new())
}

fn proof(lease: &PackageLease, at: usize) -> String {
    lease.proofs.expose_secret().lines().nth(at).unwrap().to_owned()
}

/// A shell that runs the helper for `words`, the first node of `lease`, as the engine writes it.
fn shell(lease: &PackageLease, proof: &str, words: &[&str]) -> Child {
    let mut shell = Command::new("/bin/sh")
        .args(["-c", r#"proof=$1; shift; { printf '%s\n' "$proof" | { "$@" 9<&0 0<&8 8<&-; }; } 8<&0"#, "sh", proof])
        .arg(&lease.helper)
        .args(["--service", &lease.helper_service, "--execution", &lease.execution_id, "--node", &lease.nodes[0]])
        .args(["--proof-fd", "9", "--"])
        .args(words)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    shell.stdin.as_mut().unwrap().write_all(b"given\0\n").unwrap();
    shell
}

fn runs(pid: &str) -> bool {
    Command::new("/bin/kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success()
}

/// What the shell printed, its complaints, and its exit code.
fn ended(shell: Child) -> (String, String, Option<i32>) {
    let output = shell.wait_with_output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (text(&output.stdout), text(&output.stderr), output.status.code())
}

/// L-19. The proxy of the user that is not known is not none: what runs outside then reaches nobody, and says why.
#[test]
fn what_runs_outside_never_leaves_past_a_proxy_that_could_not_be_read() {
    let bench = Bench::new("proxy", TELLS);
    let told = [("PATH", "/usr/bin:/bin"), ("SET", "engine")];
    for (proxy, complaint, set) in [
        (
            (|| Err(ProxyUnread)) as fn() -> Result<Option<UserProxy>, ProxyUnread>,
            "the network settings of this computer could not be read\ncomplaint\n",
            "http://127.0.0.1:1",
        ),
        (|| Ok(None), "complaint\n", "none"),
    ] {
        let engine = bench.engine_behind(proxy, &told, None);
        let lease = ask(&engine, bench.command("brew", &["list"])).unwrap();
        let shell = shell(&lease, &proof(&lease, 0), &["brew", "list"]);
        assert!(engine.bind(&lease.execution_id, shell.id()));
        let (said, complained, code) = ended(shell);
        let set = format!("set engine {set} {LOOPBACK_HOSTS} none none none");
        assert_eq!(
            (said.lines().nth(2), complained.as_str(), code),
            (Some(set.as_str()), complaint, Some(7)),
            "{said}"
        );
    }
}

#[test]
fn what_was_planned_runs_once_outside_with_its_words_its_input_and_its_exit_code() {
    let bench = Bench::new("runs", TELLS);
    let engine = bench.engine();
    let mut command = bench.command("brew", &["install", "a b"]);
    command.assignments.push(Assignment { name: String::from("LC_X"), value: String::from("x y") });
    command.unset.push(String::from("DROPPED"));
    let lease = ask(&engine, command).unwrap();
    assert_eq!(lease.nodes, ["node-26"]);
    let first = shell(&lease, &proof(&lease, 0), &["brew", "something", "else"]);
    assert!(engine.bind(&lease.execution_id, first.id()));
    // One shell is bound to it, and no other.
    assert!(!engine.bind(&lease.execution_id, std::process::id()));
    let (said, complaint, code) = ended(first);
    let (_, told) = said.split_once("cwd ").unwrap();
    // Not what the helper was called with, but what was planned.
    assert!(said.starts_with("args install a b\n"), "{said}");
    let expected = format!(
        "{}\nset engine http://127.0.0.1:9 {LOOPBACK_HOSTS},intranet.example none none x y\ngiven\0\n",
        bench.folder.display()
    );
    assert_eq!((told, complaint.as_str(), code), (expected.as_str(), "complaint\n", Some(7)));
    assert_eq!(engine.has_ended(Duration::ZERO), EndState::Ended);

    let (said, complaint, code) = ended(shell(&lease, &proof(&lease, 0), &["brew", "install"]));
    assert_eq!(
        (said.as_str(), complaint.as_str(), code),
        ("", "codepuppy package-manager: node-consumed\n", Some(126))
    );
    engine.finish(&lease.execution_id);
    let (_, complaint, _) = ended(shell(&lease, &proof(&lease, 0), &["brew", "install"]));
    assert_eq!(complaint, "codepuppy package-manager: inactive-execution\n");
}

#[test]
fn only_the_shell_that_was_given_the_proof_gets_a_command_run() {
    let bench = Bench::new("proof", TELLS);
    let engine = bench.engine();
    let lease = ask(&engine, bench.command("brew", &["list"])).unwrap();
    let denied = |shell: Child| {
        let (said, complaint, code) = ended(shell);
        assert_eq!((said.as_str(), complaint.as_str()), ("", "codepuppy package-manager: unauthorized\n"));
        assert_eq!(code, Some(126));
    };
    denied(shell(&lease, &"0".repeat(64), &["brew", "list"]));
    let right = shell(&lease, &proof(&lease, 0), &["brew", "list"]);
    // It says only now which shell it is, so another one that has the proof waits as well.
    let other = shell(&lease, &proof(&lease, 0), &["brew", "list"]);
    assert!(engine.bind(&lease.execution_id, right.id()));
    let (said, complaint, code) = ended(other);
    // Whichever of the two is looked at first.
    let refusals = ["unauthorized", "node-consumed"].map(|why| format!("codepuppy package-manager: {why}\n"));
    assert!(said.is_empty() && refusals.contains(&complaint) && code == Some(126), "{said}{complaint}{code:?}");
    assert_eq!(ended(right).2, Some(7));
    // A copy of the helper is another file, whatever it says.
    let lease = ask(&engine, bench.command("brew", &["list"])).unwrap();
    let copy = bench.folder.join("copy");
    fs::copy(&lease.helper, &copy).unwrap();
    denied(shell(&PackageLease { helper: copy, ..lease.clone() }, &proof(&lease, 0), &["brew", "list"]));
}

#[test]
fn what_is_not_the_brew_of_an_installation_stays_in_the_fence() {
    let bench = Bench::new("shadow", TELLS);
    let brew = bench.folder.join("prefix/bin/brew").display().to_string();
    let shadow = bench.folder.join("shadow/brew");
    program(&shadow, "#!/bin/sh\necho in the fence\n");
    let shadowed = bench.engine_finding(&format!("{}:/usr/bin:/bin", shadow.parent().unwrap().display()));
    let engine = bench.engine();
    let named = |program: &str| bench.command(program, &["list"]);
    let leaves = |engine: &EnginePackageManagers, program: &str| !ask(engine, named(program)).unwrap().nodes.is_empty();
    assert_eq!(
        [&brew, "brew", &shadow.display().to_string()].map(|program| leaves(&engine, program)),
        [true, true, false]
    );
    assert_eq!([&brew, "brew"].map(|program| leaves(&shadowed, program)), [true, false]);

    // Another file stands there by the time the shell comes to it: the helper runs what it was given, where it is.
    let lease = ask(&engine, named(&brew)).unwrap();
    fs::remove_file(&brew).unwrap();
    symlink(&shadow, &brew).unwrap();
    let shell = shell(&lease, &proof(&lease, 0), &[&brew, "list"]);
    assert!(engine.bind(&lease.execution_id, shell.id()));
    assert_eq!(ended(shell), (String::from("in the fence\n"), String::new(), Some(0)));
}

#[test]
fn an_installer_runs_from_its_own_formula_with_what_the_fence_protects_alone() {
    let bench = Bench::new("installer", TELLS);
    let prefix = bench.folder.join("prefix");
    let script = |formula: &str| prefix.join("Cellar").join(formula).join("1.0/bin/pipx");
    program(&script("pipx"), "#!/bin/sh\necho \"$0 $* $SET $PATH $PYTHONNOUSERSITE $PWD\"\n");
    program(&script("other"), "#!/bin/sh\necho never\n");
    fs::create_dir_all(bench.folder.join("open")).unwrap();
    let place = |formula: &str| {
        let _ = fs::remove_file(prefix.join("bin/pipx"));
        symlink(script(formula), prefix.join("bin/pipx")).unwrap();
    };
    let path = format!("{}:{}:/usr/bin", bench.folder.join("open").display(), prefix.join("bin").display());
    let engine = bench.engine_finding(&path);
    let install = |words: &[&str]| ask(&engine, bench.command(words[0], &words[1..])).unwrap();
    place("other");
    assert!(install(&["pipx", "install", "black"]).nodes.is_empty());
    // npm installs inside: the fence leaves its places open.
    program(&prefix.join("Cellar/node/1.0/bin/npm"), "#!/bin/sh\n");
    symlink(prefix.join("Cellar/node/1.0/bin/npm"), prefix.join("bin/npm")).unwrap();
    assert!(install(&["npm", "install", "-g", "black"]).nodes.is_empty());

    place("pipx");
    let words = ["pipx", "install", "black"];
    // It takes what lies where it starts for what it is asked to install, and that is anybody's in the one of the two.
    for (is_open, starts_in) in [(false, bench.folder.as_path()), (true, Path::new("/"))] {
        let lease = ask_where(&engine, bench.command(words[0], &words[1..]), &[], &|_| is_open).unwrap();
        let shell = shell(&lease, &proof(&lease, 0), &words);
        assert!(engine.bind(&lease.execution_id, shell.id()));
        let expected = format!("{} install black user /usr/bin 1 {}\n", script("pipx").display(), starts_in.display());
        assert_eq!(ended(shell), (expected, String::new(), Some(0)));
    }
}

#[test]
fn a_folder_is_known_by_every_name_it_has() {
    let bench = Bench::new("folder", TELLS);
    let engine = bench.engine();
    let link = bench.folder.join("link");
    symlink(&bench.folder, &link).unwrap();
    let leaves = |cwd: &Path, told: &Path| {
        let (is_open, node_id) = (|_: &Path| false, String::from("node-0"));
        let command = PlannedCommand { node_id, cwd: told.to_path_buf(), ..bench.command("brew", &["list"]) };
        let asked =
            ShellCommand { text: "brew list", shell: "/bin/sh", cwd, approved: &[], declared: &[], is_open: &is_open };
        !take(&engine, &asked, command).unwrap().nodes.is_empty()
    };
    assert!(leaves(&link, &bench.folder) && leaves(&bench.folder, &link));
    assert!(!leaves(&link, &bench.folder.join("prefix")));
    // Where the disk takes other letters for the same name.
    let named = bench.folder.to_str().unwrap().replace("cp-package", "CP-package");
    assert_eq!(leaves(&bench.folder, Path::new(&named)), Path::new(&named).exists());
}

/// What the engine says a command is, is no reason to run it: the command itself says so, and what the user agreed to.
#[test]
fn a_plan_the_command_does_not_bear_out_starts_nothing() {
    let bench = Bench::new("forged", TELLS);
    let engine = bench.engine();
    let forged = |text: &str, kind: PlannedKind, words: &[&str]| {
        let command = PlannedCommand { node_id: String::from("node-0"), kind, ..bench.command(words[0], &words[1..]) };
        let (cwd, is_open) = (command.cwd.clone(), |_: &Path| false);
        let asked = ShellCommand { text, shell: "/bin/sh", cwd: &cwd, approved: &[], declared: &[], is_open: &is_open };
        take(&engine, &asked, command).unwrap().nodes.len()
    };
    let touch = ["/bin/sh", "-c", "touch x"];
    for kind in [PlannedKind::Addon, PlannedKind::Install, PlannedKind::Homebrew] {
        assert_eq!(forged("echo safe", kind, &touch), 0);
        assert_eq!(forged("/bin/sh -c 'touch x'", kind, &touch), 0);
        assert_eq!(forged("brew ruby -e x", kind, &["brew", "ruby", "-e", "x"]), 0);
        assert_eq!(forged("brew list", kind, &["brew", "ruby", "-e", "x"]), 0);
        assert_eq!(forged("brew install jq", kind, &["brew", "install", "jq"]), 0, "nobody agreed");
        assert_eq!(forged("brew list", kind, &["brew", "list"]), 1);
    }
}

#[test]
fn the_command_of_an_extension_runs_no_program_a_fence_could_have_put_there() {
    let bench = Bench::new("addon", TELLS);
    let folder = |name: &str| bench.folder.join(name);
    let engine = bench.engine_finding(&format!("{}:{}:/bin", folder("open").display(), folder("kept").display()));
    let is_open = |real: &Path| real.starts_with(folder("open"));
    let program_of = |words: &[&str], declared: &[&str]| {
        let declared = [declared.iter().map(|word| (*word).to_owned()).collect()];
        let lease = ask_where(&engine, bench.command(words[0], &words[1..]), &declared, &is_open).unwrap();
        let ledger = engine.0.ledger();
        let nodes = &ledger.executions.get(&lease.execution_id)?.nodes;
        nodes.values().next().map(|node| node.command.program.clone())
    };
    let kept = folder("kept/tool-addon");
    program(&kept, TELLS);
    let words = ["tool-addon", "install"];
    assert_eq!(program_of(&words, &words), Some(kept.display().to_string()));
    assert_eq!(program_of(&words, &["tool-addon"]), None, "not what was declared");
    // One of the fence stands in front of it now, or is what it leads to.
    program(&folder("open/tool-addon"), TELLS);
    assert_eq!(program_of(&words, &words), None);
    fs::remove_file(folder("open/tool-addon")).unwrap();
    fs::remove_file(&kept).unwrap();
    program(&folder("open/other"), TELLS);
    symlink(folder("open/other"), &kept).unwrap();
    assert_eq!(program_of(&words, &words), None);
}

/// AC-14 (15 of the reading of 2026-12-27). A path counts like a name, and by everything on the way to it, that it runs
/// with and that its words name. What such a program starts itself by a name of the system is that of the system.
#[test]
fn what_an_extension_declares_leaves_the_fence_only_with_nothing_of_a_fence_in_it() {
    const LEAVES: &str = "/ 1 user\n";
    const STAYS: &str = "in the fence";
    let bench = Bench::new("addon-ways", TELLS);
    let at = |words: &str| words.replace('@', &format!("{}/", bench.folder.display()));
    for (name, runs) in [
        ("open/tool", "/bin/sh"),
        ("open/interpreter", "/bin/sh"),
        ("open/sh", "/bin/sh"),
        ("open/ls", "/bin/sh"),
        ("kept/tool", "/bin/sh"),
        ("kept/with-one-there", "@open/interpreter"),
        ("kept/with-a-script", "@kept/with-one-there"),
        ("kept/with-a-name-there", "/usr/bin/env interpreter"),
        ("kept/with-a-name", "/usr/bin/env sh"),
        ("kept/with-a-name-and-more", "/usr/bin/env -S sh -e"),
        ("kept/with-who-knows-what", "/usr/bin/env A=b sh"),
        ("kept/bunx", "/bin/sh"),
        ("kept/pnpm", "/bin/sh"),
        ("kept/pipx", "/bin/sh"),
    ] {
        let says = if name.starts_with("open") { "planted" } else { "$(ls -d /) $PYTHONNOUSERSITE $SET" };
        program(&bench.folder.join(name), &format!("#!{}\necho \"{says}\"\n", at(runs)));
    }
    for (name, to) in [
        ("open/leads-out", "kept/tool"),
        ("kept/leads-in", "open/tool"),
        ("kept/leads-by", "open"),
        ("planted", "open/tool"),
    ] {
        symlink(bench.folder.join(to), bench.folder.join(name)).unwrap();
    }
    let engine = bench.engine_finding(&at("@open:@kept:/usr/bin:/bin"));
    let is_open = |real: &Path| real.starts_with(bench.folder.join("open"));
    let says = |words: &str| {
        let words = at(words);
        let words: Vec<_> = words.split(' ').collect();
        let declared = [words.iter().map(|word| (*word).to_owned()).collect()];
        let lease = ask_where(&engine, bench.command(words[0], &words[1..]), &declared, &is_open).unwrap();
        if lease.nodes.is_empty() {
            return STAYS.to_owned();
        }
        let shell = shell(&lease, &proof(&lease, 0), &words);
        assert!(engine.bind(&lease.execution_id, shell.id()));
        ended(shell).0
    };
    let ways = [
        ("@kept/tool install", LEAVES),
        ("@kept/with-a-name install", LEAVES),
        ("@kept/with-a-name-and-more install", LEAVES),
        ("/bin/sh @kept/tool", LEAVES),
        ("with-a-name install", LEAVES),
        ("sh @kept/tool", STAYS),
        ("@open/tool", STAYS),
        ("@open/leads-out", STAYS),
        ("@kept/leads-in", STAYS),
        ("@kept/leads-by/tool", STAYS),
        ("@kept/with-one-there", STAYS),
        ("@kept/with-a-script", STAYS),
        ("@kept/with-a-name-there", STAYS),
        ("@kept/with-who-knows-what", STAYS),
        ("/bin/sh @open/tool", STAYS),
        ("/bin/sh ./open/tool", STAYS),
        ("/bin/sh planted", STAYS),
        ("interpreter", STAYS),
        // They look for it where they start, or among what they keep.
        ("/usr/bin/python3 -m planted", STAYS),
        ("bunx tool", STAYS),
        ("pnpm dlx tool", STAYS),
        ("@kept/pipx run tool", STAYS),
        ("@kept/pipx install tool", LEAVES),
    ];
    assert_eq!(ways.map(|(words, _)| (words, says(words))), ways.map(|(words, said)| (words, said.to_owned())));
}

/// `uvx` and `npx` are those of the application, so that an extension installs on a computer that has neither.
#[test]
fn the_installation_an_extension_declares_runs_on_the_programs_of_the_application() {
    let bench = Bench::new("runners", TELLS);
    let [uvx, node, npx_cli, own] =
        ["uvx", "node", "npx-cli.js", "own"].map(|name| bench.folder.join("application").join(name));
    program(&uvx, TELLS);
    program(&node, TELLS);
    let from_uvx = ["uvx", "sketchpad-mcp==1.0.0", "install-addon", "My Add-ons"];
    let from_npx = ["npx", "-y", "sketchpad-addon@1.0.0", "install"];
    let runs = |engine: &EnginePackageManagers, words: &[&str]| {
        let declared = [words.iter().map(|word| (*word).to_owned()).collect()];
        // Nobody looks for them, so it says nothing that a program in the fence may write everywhere.
        let lease = ask_where(engine, bench.command(words[0], &words[1..]), &declared, &|_| true).unwrap();
        let shell = shell(&lease, &proof(&lease, 0), words);
        assert!(engine.bind(&lease.execution_id, shell.id()));
        let (said, _, code) = ended(shell);
        (said.lines().next().unwrap_or_default().to_owned(), code)
    };
    let expected = [
        format!("args {}", from_uvx[1..].join(" ")),
        format!("args {} --prefix {} {}", npx_cli.display(), own.display(), from_npx[1..].join(" ")),
    ];
    let runners = AddonRunners { uvx, node, npx_cli, python: None, own };
    let engine = bench.engine_with("/usr/bin:/bin", Some(runners));
    assert_eq!([&from_uvx, &from_npx].map(|words| runs(&engine, words)), expected.map(|said| (said, Some(7))));
    // A package of the folder it runs in is anybody's who can write there, and one of a registry or an address is not.
    fs::create_dir(bench.folder.join("pkg")).unwrap();
    for (words, leaves) in [
        ("uvx --from ./pkg x", false),
        ("npx pkg/../pkg", false),
        ("uvx --from=file:./pkg x", false),
        ("uvx pkg==1.0", true),
        ("npx -y @scope/pkg install", true),
        ("uvx --from git+ssh://git@example.com/x/pkg.git@main x", true),
    ] {
        let words: Vec<_> = words.split(' ').collect();
        let declared = [words.iter().map(|word| (*word).to_owned()).collect()];
        let lease = ask_where(&engine, bench.command(words[0], &words[1..]), &declared, &|_| true).unwrap();
        assert_eq!(!lease.nodes.is_empty(), leaves, "{words:?}");
    }
    // Without them the shell looks for its own, in the fence, and has none here.
    let engine = bench.engine();
    assert_eq!([&from_uvx, &from_npx].map(|words| runs(&engine, words).1), [Some(127); 2]);
}

#[test]
fn a_program_that_a_signal_ends_ends_the_command_the_same_way() {
    let bench = Bench::new("signal", "#!/bin/sh\nkill -TERM $$\n");
    let engine = bench.engine();
    let lease = ask(&engine, bench.command("brew", &["list"])).unwrap();
    let shell = shell(&lease, &proof(&lease, 0), &["brew", "list"]);
    assert!(engine.bind(&lease.execution_id, shell.id()));
    let status = shell.wait_with_output().unwrap().status;
    // The shell says so of the last program it ran.
    assert_eq!(status.code().or(status.signal().map(|signal| 128 + signal)), Some(128 + 15));
}

#[test]
fn a_command_that_is_given_up_ends_with_everything_it_started() {
    let bench = Bench::new("stop", STAYS);
    let engine = bench.engine();
    for reason in [PackageStop::Cancelled, PackageStop::Timeout] {
        let (lease, shell, pids) = bench.staying(&engine);
        assert!(pids.iter().all(|pid| runs(pid)));
        assert_eq!(engine.has_ended(Duration::ZERO), EndState::StillThere);
        engine.cancel(&lease.execution_id, reason);
        assert_eq!(engine.has_ended(LONG), EndState::Ended);
        assert_eq!(pids.iter().filter(|pid| runs(pid)).count(), 0);
        let (_, complaint, code) = ended(shell);
        assert_eq!((complaint.as_str(), code), ("codepuppy package-manager: inactive-execution\n", Some(126)));
    }
}

#[test]
fn a_command_ends_with_the_helper_that_waits_for_it() {
    let bench = Bench::new("helper-gone", STAYS);
    let engine = bench.engine();
    let (_, mut shell, pids) = bench.staying(&engine);
    // As the engine ends a shell; it says so later, or never when it is gone itself.
    let group = format!("-{}", shell.id());
    assert!(Command::new("/bin/kill").args(["-KILL", "--", &group]).status().unwrap().success());
    shell.wait().unwrap();
    assert_eq!(engine.has_ended(LONG), EndState::Ended);
    assert_eq!(pids.iter().filter(|pid| runs(pid)).count(), 0);
}

#[test]
fn an_engine_that_is_closed_ends_its_own_commands_and_no_others() {
    let bench = Bench::new("close", STAYS);
    let (closed, kept) = (bench.engine(), bench.engine());
    let (lease, shell, pids) = bench.staying(&closed);
    let (_other, mut other_shell, others) = bench.staying(&kept);
    closed.close(PackageStop::AppQuitting);
    assert_eq!(closed.has_ended(LONG), EndState::Ended);
    assert_eq!(pids.iter().filter(|pid| runs(pid)).count(), 0);
    assert!(others.iter().all(|pid| runs(pid)));
    assert_ne!(ended(shell).2, Some(0));
    assert!(!closed.bind(&lease.execution_id, 1));
    assert!(ask(&closed, bench.command("brew", &["list"])).is_err());
    drop(kept);
    let deadline = Instant::now() + LONG;
    while others.iter().any(|pid| runs(pid)) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(others.iter().filter(|pid| runs(pid)).count(), 0);
    other_shell.wait().unwrap();
}

/// Scene `engineRestart`: an engine that broke down leaves the shells it started. One that installs has folders open
/// nobody watches any more.
#[test]
fn an_installation_in_the_fence_ends_with_its_engine() {
    let bench = Bench::new("left", STAYS);
    program(&bench.folder.join("bin/cargo"), "#!/bin/sh");
    let home = bench.folder.display().to_string();
    let path = format!("{home}/bin:/usr/bin:/bin");
    let left = |goes_on: bool| {
        let engine = bench.engine_of(&[("PATH", &path), ("HOME", &home)], None);
        let words = "cargo install --root /opt/own x".to_owned();
        let goes = engine.of_commands(&[words], &bench.folder, || None);
        assert_eq!(goes.len(), 1);
        let lease = engine.authorize(Vec::new(), goes).unwrap();
        let mut shell = Command::new("/bin/sh");
        let line = "trap '' TERM; sleep 60 & echo $!; wait";
        let mut shell = shell.args(["-c", line]).process_group(0).stdout(Stdio::piped()).spawn().unwrap();
        let mut child = String::new();
        BufReader::new(shell.stdout.take().unwrap()).read_line(&mut child).unwrap();
        assert!(engine.bind(&lease.execution_id, shell.id()));
        if goes_on {
            // What a command leaves running once it has ended is the user's.
            engine.finish(&lease.execution_id);
        }
        engine.close(PackageStop::EngineDisconnected);
        assert_eq!(engine.has_ended(LONG), EndState::Ended);
        assert_eq!(runs(child.trim()), goes_on);
        shell.kill().ok();
        shell.wait().unwrap();
        Command::new("/bin/kill").arg(child.trim()).stderr(Stdio::null()).status().unwrap();
    };
    left(false);
    left(true);
}

/// A shell that leads no group of its own cannot be ended by it: it is there, whatever it was told. It is kept, and told
/// again, until it has gone.
#[test]
fn an_installation_that_does_not_end_is_not_said_to_have() {
    let bench = Bench::new("stays", STAYS);
    let engine = bench.engine();
    let lease = ask(&engine, bench.command("brew", &["list"])).unwrap();
    let mut shell = Command::new("/bin/sleep").arg("600").spawn().unwrap();
    assert!(engine.bind(&lease.execution_id, shell.id()));
    engine.close(PackageStop::EngineDisconnected);
    let told = engine.has_ended(LONG);
    assert!(runs(&shell.id().to_string()));
    let again = engine.has_ended(Duration::ZERO);
    shell.kill().unwrap();
    shell.wait().unwrap();
    assert_eq!((told, again, engine.has_ended(LONG)), (EndState::StillThere, EndState::StillThere, EndState::Ended));
}

/// The shell runs, and the system says nothing of it as its engine is closed. It is kept, and told to end again.
#[test]
fn a_shell_the_system_says_nothing_of_is_not_said_to_have_ended() {
    let bench = Bench::new("unsaid", STAYS);
    let engine = bench.engine();
    let lease = ask(&engine, bench.command("brew", &["list"])).unwrap();
    let mut shell = Command::new("/bin/sleep").arg("600").process_group(0).spawn().unwrap();
    assert!(engine.bind(&lease.execution_id, shell.id()));
    let told = {
        let _unsaid = crate::process::unsaid::Unsaid::of(shell.id(), crate::process::unsaid::What::All);
        engine.close(PackageStop::EngineDisconnected);
        engine.has_ended(LONG)
    };
    let again = engine.has_ended(LONG);
    let has_gone = shell.try_wait().unwrap().is_some();
    shell.kill().ok();
    shell.wait().unwrap();
    assert_eq!((told, again, has_gone), (EndState::Unknown, EndState::Ended, true));
}

/// What RubyGems has in a folder it installs into (`Gem::REPOSITORY_SUBDIRECTORIES`).
const IN_GEMS: [&str; 7] = ["build_info", "cache", "doc", "extensions", "gems", "plugins", "specifications"];

/// Where the installation or change `command` goes for a user who tells their tools `told`, with stand-ins for the
/// managers that answer like the real ones: the folders, what is written there, and whether it is their own setting.
fn goes(bench: &Bench, told: &[(&str, &str)], command: &str) -> Option<(Vec<String>, Vec<String>, bool)> {
    let [home, bin] = ["home", "bin"].map(|name| bench.folder.join(name).display().to_string());
    let path = format!("{bin}:/usr/bin:/bin");
    let told = [&[("HOME", home.as_str()), ("PATH", &path)], told].concat();
    let engine = bench.engine_of(&told, None);
    let fence = || Some(String::from("(version 1)(allow default)"));
    let cwd = bench.folder.join("project");
    for folder in [Path::new(&home), &cwd] {
        fs::create_dir_all(folder).unwrap();
    }
    let [to] = <[Destination; 1]>::try_from(engine.of_commands(&[command.to_owned()], &cwd, fence)).ok()?;
    let short = |path: &str| path.replace(bench.folder.to_str().unwrap(), "");
    let folders = to.folders.iter().map(|folder| short(folder.to_str().unwrap())).collect();
    let writes = to.writes.iter().map(|place| short(place.path())).collect();
    let mut opened = to.writes.iter().chain(&to.also).map(|place| Path::new(place.path()));
    assert!(opened.all(|place| to.folders.iter().any(|folder| place.starts_with(folder))), "{to:?}");
    Some((folders, writes, engine.is_their_own(&to, fence)))
}

/// Without `--user` pip installs into the Python it runs with, when that is the user's and nobody else looks after it,
/// and otherwise where `--user` says. Which Python that is nobody knows once another was put in front.
#[test]
fn pip_installs_into_the_python_it_runs_with() {
    let bench = Bench::new("own-python", TELLS);
    let home = bench.folder.join("home");
    // It is the one of the home, unless a file where it is started names another, as with pyenv.
    let says = r#"case "$*" in "-m site --user-base") echo "$HOME/python";;
        "-I -c "*) if test -f version; then cat version; else cat "$HOME/version"; fi;; esac"#;
    program(&bench.folder.join("bin/own-python"), &format!("#!/bin/sh\n{says}"));
    symlink("own-python", bench.folder.join("bin/python3")).unwrap();
    program(&bench.folder.join("bin/pip3"), &format!("#!{}/bin/own-python\n", bench.folder.display()));
    for folder in ["home/3.1", "home/3.2", "project/sub"] {
        fs::create_dir_all(bench.folder.join(folder)).unwrap();
    }
    let is = |at: &str, says: &str| fs::write(bench.folder.join(at).join("version"), says).unwrap();
    let version = |name: &str| home.join(name).display().to_string();
    let into = |folder: &str, own: bool| Some((vec![folder.to_owned()], vec![folder.to_owned()], own));
    let user = ["/home/python/bin", "/home/python/lib/python"].map(str::to_owned).to_vec();
    let user = Some((vec![String::from("/home/python")], user, true));

    is("home", &version("3.1"));
    for command in
        ["pip3 install x", "python3 -m pip install -i https://mirror.example -r all.txt", "pip3 install -e ."]
    {
        assert_eq!(goes(&bench, &[], command), into("/home/3.1", true), "{command}");
    }
    assert_eq!(goes(&bench, &[], "pip3 install --user x"), user, "the command says it");
    for elsewhere in ["--target=x", "--prefix /x", "-t x", "--dry-run", "--help"] {
        assert_eq!(goes(&bench, &[], &format!("pip3 install {elsewhere} x")), None, "{elsewhere}");
    }
    // An environment, or a Python that pip refuses. One the user may not write, and one that does not say it.
    for (said, goes_to) in [("/", None), ("/usr", user.clone()), ("", user)] {
        is("home", said);
        assert_eq!(goes(&bench, &[], "pip3 install x"), goes_to, "{said:?}");
    }

    is("home", &version("3.1"));
    is("project/sub", &version("3.2"));
    let path = format!("{}/bin:/usr/bin:/bin", bench.folder.display());
    let engine = bench.engine_of(&[("HOME", home.to_str().unwrap()), ("PATH", &path)], None);
    let fence = || Some(String::from("(version 1)(allow default)"));
    let folders = |line: &[&str]| -> Vec<PathBuf> {
        let line: Vec<_> = line.iter().map(|command| (*command).to_owned()).collect();
        let found = engine.of_commands(&line, &bench.folder.join("project"), fence);
        let text = engine.of_a_shell(&line.join(" && "), &[], &bench.folder.join("project"), fence);
        assert_eq!(found, text);
        found.into_iter().flat_map(|to| to.folders).collect()
    };
    assert_eq!(folders(&["ls", "pip3 install x"]), [home.join("3.1")]);
    assert_eq!(folders(&["cd sub", "pip3 install x"]), [home.join("3.2")]);
    for before in
        [". .venv/bin/activate", "source \"$X\"", "export PATH=/x", "PATH=/x", "conda activate x", "cd \"$X\""]
    {
        assert!(folders(&[before, "pip3 install x"]).is_empty(), "{before}");
    }
}

/// Each manager says itself where it installs, or its variables do, and an option of the command before either. Only
/// what the user's own settings say is their own word.
#[test]
fn a_manager_installs_where_its_command_the_user_or_the_manager_itself_says() {
    let bench = Bench::new("goes", TELLS);
    let manager = |name: &str, says: &str| program(&bench.folder.join("bin").join(name), &format!("#!/bin/sh\n{says}"));
    // It reads an option, a variable, a file of the project and its own setting, in this order, as npm does.
    manager(
        "npm",
        r#"case "$1 $2 $*" in "prefix -g "*) ;; *) exit 9;; esac
        for word; do test "$last" = --prefix && { echo "$word"; exit; }; last=$word; done
        if test -n "$NPM_CONFIG_PREFIX"; then echo "$NPM_CONFIG_PREFIX"
        elif test -f prefix; then echo "$PWD/$(cat prefix)"; else echo "$HOME/npm"; fi"#,
    );
    manager("pnpm", "echo undefined");
    manager(
        "yarn",
        r#"case "$*" in "global dir"*) echo "$HOME/yarn";; "global bin"*) echo "$HOME/yarn-bin";; *) echo undefined;; esac"#,
    );
    manager("bun", "exit 1");
    manager("uv", r#"case "$*" in "tool dir") echo "$UV_TOOL_DIR";; "tool dir --bin") echo "$HOME/uv-bin";; esac"#);
    manager("go", r#"test "$*" = "env GOBIN" && echo "$HOME/go/bin""#);
    manager(
        "gem",
        r#"case "$*" in "env gemdir") echo "${GEM_HOME-/gems}";; "env gempath") echo "$HOME/.gem/ruby:/gems";; esac"#,
    );
    manager("own-python", r#"test "$*" = "-m site --user-base" && echo "$HOME/python""#);
    manager("cargo", "exit 1");
    manager("pipx", "exit 1");
    let line = format!("#!{}/bin/own-python\n", bench.folder.display());
    program(&bench.folder.join("bin/pip3"), &line);
    symlink("own-python", bench.folder.join("bin/python3")).unwrap();

    let at = |folders: &[&str], writes: &[&str], own: bool| {
        let all = |paths: &[&str]| paths.iter().map(|path| (*path).to_owned()).collect();
        Some((all(folders), all(writes), own))
    };
    let npm = |prefix: &str, own: bool| {
        at(&[prefix], &[&format!("{prefix}/lib/node_modules"), &format!("{prefix}/bin")], own)
    };
    let cargo = |root: &str, own: bool| {
        at(
            &[root],
            &["bin", ".crates.toml", ".crates2.json"]
                .map(|name| format!("{root}/{name}"))
                .each_ref()
                .map(String::as_str),
            own,
        )
    };
    for command in ["npm i -g x", "npm install --global x", "npm update -g", "npm uninstall -g x"] {
        assert_eq!(goes(&bench, &[], command), npm("/home/npm", true), "{command}");
    }
    assert_eq!(goes(&bench, &[("NPM_CONFIG_PREFIX", "/own")], "npm i -g x"), npm("/own", true));
    // The command says it, by an option, for this one program, or with the home of the user in it.
    assert_eq!(goes(&bench, &[], "npm i -g --prefix /told x"), npm("/told", false));
    assert_eq!(goes(&bench, &[], "NPM_CONFIG_PREFIX=/told npm i -g x"), npm("/told", false));
    for told in ["~/told", "$HOME/told", "\"${HOME}/told\""] {
        assert_eq!(goes(&bench, &[], &format!("npm i -g --prefix {told} x")), npm("/home/told", false), "{told}");
        assert_eq!(goes(&bench, &[], &format!("NPM_CONFIG_PREFIX={told} npm i -g x")), npm("/home/told", false));
    }
    // And so does a file of the project.
    fs::write(bench.folder.join("project/prefix"), "vendored").unwrap();
    assert_eq!(goes(&bench, &[], "npm i -g x"), npm("/project/vendored", false));
    fs::remove_file(bench.folder.join("project/prefix")).unwrap();
    for command in ["npm i x", "npm ls -g", "npm run update -g", "SOME=1 npm i -g x", "npm i -g $PREFIX"] {
        assert_eq!(goes(&bench, &[], command), None, "{command}");
    }

    let pnpm = |home: &str| {
        at(
            &[home],
            &["global", "bin", ".tools", ""]
                .map(|name| format!("{home}/{name}"))
                .each_ref()
                .map(|path| path.trim_end_matches('/')),
            true,
        )
    };
    assert_eq!(goes(&bench, &[], "pnpm add -g x"), pnpm("/home/Library/pnpm"));
    assert_eq!(goes(&bench, &[("PNPM_HOME", "/own")], "pnpm remove -g x"), pnpm("/own"));
    // A mirror moves nothing. What else is written in front of it may.
    assert_eq!(
        goes(&bench, &[], "npm_config_registry=https://mirror.example pnpm add -g x"),
        pnpm("/home/Library/pnpm")
    );
    let both = |folders: [&str; 2], own: bool| at(&folders, &folders, own);
    assert_eq!(goes(&bench, &[], "yarn global add x"), both(["/home/yarn", "/home/yarn-bin"], true));
    let bun = [("BUN_INSTALL", "/own")];
    assert_eq!(goes(&bench, &bun, "bun add -g x"), both(["/own/install/global", "/own/bin"], true));
    let uv = [("UV_TOOL_DIR", "/own")];
    assert_eq!(goes(&bench, &uv, "uv tool install --python 3.12 x"), both(["/own", "/home/uv-bin"], true));
    assert_eq!(goes(&bench, &uv, "uv tool upgrade x"), both(["/own", "/home/uv-bin"], true));
    assert_eq!(goes(&bench, &uv, "uv tool run x"), None);
    let pip = |base: &str| at(&[base], &[&format!("{base}/bin"), &format!("{base}/lib/python")], true);
    for command in ["pip3 install --user x", "python3 -m pip install --user x"] {
        assert_eq!(goes(&bench, &[], command), pip("/home/python"), "{command}");
        assert_eq!(goes(&bench, &[("PYTHONUSERBASE", "/own")], command), pip("/own"), "{command}");
    }
    assert_eq!(goes(&bench, &[], "cargo install x"), cargo("/home/.cargo", true));
    assert_eq!(goes(&bench, &[("CARGO_HOME", "/own")], "cargo install x"), cargo("/own", true));
    assert_eq!(goes(&bench, &[("CARGO_HOME", "/own")], "cargo install --root=/told x"), cargo("/told", false));
    assert_eq!(goes(&bench, &[], "cargo +nightly install --root tools x"), cargo("/project/tools", false));
    assert_eq!(goes(&bench, &[], "go install example.com/x@latest"), at(&["/home/go/bin"], &["/home/go/bin"], true));
    let gem = |folder: &str, own: bool| {
        let all = IN_GEMS.into_iter().chain(["bin"]).map(|name| format!("{folder}/{name}")).collect::<Vec<_>>();
        at(&[folder], &all.iter().map(String::as_str).collect::<Vec<_>>(), own)
    };
    assert_eq!(goes(&bench, &[("GEM_HOME", "/own")], "gem install x"), gem("/own", true));
    assert_eq!(goes(&bench, &[], "gem install --user-install x"), gem("/home/.gem/ruby", false));
    // The home itself nobody opens, but what gem has in there.
    assert_eq!(goes(&bench, &[], "gem install -i ~ x"), gem("/home", false));
    // Of the folder with the completions only these are opened, so the card names them and never all of it.
    let of_pipx = |home: &str, bin: &str, man: &str, completions: &str| {
        let parts = ["bash-completion/completions", "zsh/site-functions", "fish/vendor_completions.d"];
        let parts = parts.map(|part| format!("{completions}/{part}"));
        at(&[&[home, bin, man][..], &parts.each_ref().map(String::as_str)].concat(), &[home, bin, man], true)
    };
    let told = ["PIPX_HOME", "PIPX_BIN_DIR", "PIPX_MAN_DIR", "PIPX_COMPLETION_DIR"];
    let tools = ["/tools/pipx", "/tools/bin", "/tools/man", "/tools"];
    let all: Vec<_> = told.into_iter().zip(tools).collect();
    assert_eq!(goes(&bench, &all, "pipx install x"), of_pipx(tools[0], tools[1], tools[2], tools[3]));
    let pipx = [("PIPX_HOME", "/own"), ("PIPX_BIN_DIR", "/own-bin")];
    let own = of_pipx("/own", "/own-bin", "/home/.local/share/man", "/home/.local/share");
    assert_eq!(goes(&bench, &pipx, "pipx install x"), own);
    assert_eq!(goes(&bench, &pipx, "pipx upgrade x"), own);
    assert_eq!(goes(&bench, &pipx, "pipx ensurepath"), None);
    let mirrored = "PIP_INDEX_URL=https://mirror.example/simple pipx install x";
    assert_eq!(goes(&bench, &pipx, mirrored), own);

    // Of a whole text each is asked for with what stands in front of it, and is there once, also when the user agreed to
    // its words alone.
    let home = bench.folder.join("home");
    let (home, path) = (home.to_str().unwrap(), format!("{}/bin:/usr/bin:/bin", bench.folder.display()));
    let engine = bench.engine_of(&[("HOME", home), ("PATH", &path)], None);
    let words = ["npm", "i", "-g", "x"].map(str::to_owned).to_vec();
    let text = "NPM_CONFIG_PREFIX=/told npm i -g x && npm i -g y";
    let all = engine
        .of_a_shell(text, &[words], &bench.folder.join("project"), || Some(String::from("(version 1)(allow default)")));
    let folders: Vec<_> = all.iter().flat_map(|to| to.folders.clone()).collect();
    assert_eq!(folders, [PathBuf::from("/told"), Path::new(home).join("npm")]);

    // A version manager writes a program of its own for each one, which is what the user finds.
    let shims = bench.folder.join("shims");
    fs::create_dir(&shims).unwrap();
    fs::copy(bench.folder.join("bin/npm"), shims.join("npm")).unwrap();
    let path = format!("{}:/usr/bin:/bin", shims.display());
    let through = at(&["/home/npm", "/shims"], &["/home/npm/lib/node_modules", "/home/npm/bin", "/shims"], true);
    assert_eq!(goes(&bench, &[("PATH", &path)], "npm i -g x"), through);

    // Volta stands in for npm, and installs in its own folder whatever npm says.
    fs::rename(bench.folder.join("bin/npm"), bench.folder.join("bin/volta-shim")).unwrap();
    symlink("volta-shim", bench.folder.join("bin/npm")).unwrap();
    let (folders, writes, own) = goes(&bench, &[("VOLTA_HOME", "/own")], "npm i -g x").unwrap();
    assert_eq!((folders, own), (vec![String::from("/own")], true));
    assert!(writes.contains(&String::from("/own/tools/image/packages")) && writes.contains(&String::from("/own/bin")));
}

/// AC-14 (B-144). A folder nobody can look into, before an installation or after it, is not an empty one: what came of it
/// is not said then, but that what it was asked for is there.
#[test]
fn what_came_of_an_installation_is_not_said_of_a_folder_nobody_can_look_into() {
    let bench = Bench::new("unseen", TELLS);
    program(&bench.folder.join("bin/cargo"), "#!/bin/sh");
    let own = bench.folder.join("own");
    let programs = own.join("bin");
    let is = |mode: u32| fs::set_permissions(&programs, fs::Permissions::from_mode(mode)).unwrap();
    let home = bench.folder.join("home").display().to_string();
    let path = format!("{}:{}:/usr/bin:/bin", programs.display(), bench.folder.join("bin").display());
    let engine = bench.engine_of(&[("PATH", &path), ("HOME", &home)], None);
    let line = format!("cargo install --root {} x", own.display());
    // The rights of the folder before and after it, and what the installation puts there beside a program that is old.
    let came_of = |before: u32, new: &str, after: u32| {
        fs::create_dir_all(&programs).unwrap();
        is(0o755);
        fs::remove_dir_all(&own).unwrap();
        program(&programs.join("old"), "#!/bin/sh");
        is(before);
        let goes = engine.of_commands(std::slice::from_ref(&line), &bench.folder, || None);
        let lease = engine.authorize(Vec::new(), goes).unwrap();
        is(0o755);
        if !new.is_empty() {
            program(&programs.join(new), "#!/bin/sh");
        }
        is(after);
        let landed = engine.finish(&lease.execution_id).pop();
        landed.map(|of| of.programs.into_iter().map(|(name, _)| name).collect::<Vec<_>>().join(" "))
    };
    // One that is listed and says nothing of what is in it (0444) is not seen either.
    let rows = [
        (0o755, "x", 0o755, Some("x")),
        (0o755, "y", 0o755, Some("y")),
        (0o755, "", 0o755, Some("")),
        (0o311, "x", 0o755, Some("x")),
        (0o444, "x", 0o755, Some("x")),
        (0o311, "y", 0o755, None),
        (0o444, "y", 0o755, None),
        (0o311, "", 0o755, None),
        (0o755, "x", 0o311, None),
        (0o755, "x", 0o444, None),
        (0o311, "x", 0o311, None),
    ];
    let said = rows.map(|(before, new, after, _)| (before, new, after, came_of(before, new, after)));

    // What stayed in the fence says so only where nothing came of it.
    let prefix = bench.folder.join("prefix/bin");
    let is = |mode: u32| fs::set_permissions(&prefix, fs::Permissions::from_mode(mode)).unwrap();
    let path = format!("{}:/usr/bin:/bin", prefix.display());
    let engine = bench.engine_of(&[("PATH", &path), ("HOME", &home)], None);
    let stayed = |after: u32| {
        let goes = engine.of_commands(&["brew install jq".to_owned()], &bench.folder, || None);
        let lease = engine.authorize(Vec::new(), goes).unwrap();
        is(after);
        let landed = engine.finish(&lease.execution_id).pop();
        is(0o755);
        landed.map(|of| of.is_kept)
    };
    let right = rows.map(|(before, new, after, said)| (before, new, after, said.map(str::to_owned)));
    assert_eq!((said, [0o755, 0o311].map(stayed)), (right, [Some(true), None]));
}

/// AC-14 (13 of the reading of 2026-12-27). What an installation starts or loads of what is there already is told with
/// where it goes: all it has in the first of its folders, and what the manager or the user adds, with every link on the
/// way. Nobody can tell it where the command takes something of this computer, or may.
#[test]
fn what_an_installation_loads_is_told_with_every_way_to_it() {
    let bench = Bench::new("loads", TELLS);
    let at = |name: &str| bench.folder.join(name).display().to_string();
    program(&bench.folder.join("bin/pipx"), "#!/bin/sh\nexit 1\n");
    program(&bench.folder.join("bin/port"), "#!/bin/sh\nexit 1\n");
    let says = r#"case "$*" in "env gemdir") echo /gems;; "env gempath") echo "$HOME/.gem/ruby:/gems";; esac"#;
    program(&bench.folder.join("bin/gem"), &format!("#!/bin/sh\n{says}\n"));
    for folder in ["own", "home", "project/here"] {
        fs::create_dir_all(bench.folder.join(folder)).unwrap();
    }
    symlink("own", bench.folder.join("linked")).unwrap();
    fs::write(bench.folder.join("project/y-1.0.gem"), "").unwrap();
    let path = format!("{}:{}:/usr/bin:/bin", at("bin"), at("prefix/bin"));
    let told =
        [("HOME", at("home")), ("PATH", path), ("PIPX_HOME", at("linked")), ("PIPX_DEFAULT_PYTHON", "/py".into())];
    let engine = bench.engine_of(&told.each_ref().map(|(name, value)| (*name, value.as_str())), None);
    let fence = || Some(String::from("(version 1)(allow default)"));
    let loads = |line: &str| {
        let line: Vec<_> = line.split(" && ").map(str::to_owned).collect();
        let to = engine.of_commands(&line, &bench.folder.join("project"), fence).pop().unwrap();
        let short = |path: String| path.replace(bench.folder.to_str().unwrap(), "");
        to.loads.map(|loads| loads.into_iter().map(short).collect::<Vec<_>>())
    };
    let some = |all: &[&str]| Some(all.iter().map(|path| (*path).to_owned()).collect::<Vec<_>>());
    for (line, given) in [
        ("pipx install x", &[][..]),
        ("pipx install --python python3.12 x==1.0", &[]),
        ("pipx install git+https://example.com/x.git@main", &[]),
        ("pipx install git+ssh://git@example.com/x/y.git", &[]),
        ("cd here && pipx install x", &[]),
        // What it names by a whole path it loads too.
        ("pipx install /downloads/x.whl", &["/downloads/x.whl"]),
        ("pipx install 'x @ file:///x'", &["/x"]),
        ("pipx install --python=/other/python x", &["/other/python"]),
    ] {
        assert_eq!(loads(line), some(&[&["/linked", "/own", "/py"], given].concat()), "{line}");
    }
    let in_gems = |folder: &str, more: &[&str]| {
        let own = IN_GEMS.map(|name| format!("{folder}/{name}")).to_vec();
        Some([own, ["/home/.gem/ruby", "/gems"].iter().chain(more).map(|path| (*path).to_owned()).collect()].concat())
    };
    assert_eq!(loads("gem install x:1.0"), in_gems("/gems", &[]));
    assert_eq!(loads("gem install x -- --with-x=/x"), in_gems("/gems", &["/x"]));
    for line in ["gem install -i ~ x", "gem install --install-dir ~ x", "gem install --install-dir=$HOME x"] {
        assert_eq!(loads(line), in_gems("/home", &[]), "{line}");
    }
    assert_eq!(loads("gem install -i gems x"), in_gems("/project/gems", &[]));
    assert_eq!(loads("port install x"), some(&["/opt/local"]));
    assert_eq!(loads("brew install some/tap/x"), some(&[]));
    for line in [
        "pipx install ./x",
        "pipx install .",
        "pipx install x.whl",
        "pipx install here",
        "pipx install 'x @ file:./x'",
        "pipx install --pip-args=--pre x",
        "cd \"$X\" && pipx install x",
        "gem install x.gem",
        "git clone https://example.com/made && pipx install made/",
        "gem install y",
        "gem install y:1.0",
        "gem install -n bin x",
        "gem install",
    ] {
        assert_eq!(loads(line), None, "{line}");
    }
}

/// AC-14 and U-53 (the order of 2026-12-27 on add-ons). What the add-on of an extension writes in the fence is told before
/// it runs: the folders of its application, those its words name, and those of a manager that no fence leaves open. One
/// that may not be opened is left out, and one of which nobody knows anything is told of by nobody.
#[test]
fn an_add_on_writes_where_its_application_its_words_and_its_manager_say() {
    let bench = Bench::new("addon-goes", TELLS);
    let at = |name: &str| bench.folder.join(name).display().to_string();
    for name in ["bunx", "pipx", "tool-addon"] {
        program(&bench.folder.join("bin").join(name), "#!/bin/sh\nexit 1\n");
    }
    let says = r#"case "$*" in "env gemdir") echo /gems;; "env gempath") echo "$HOME/.gem/ruby:/gems";; esac"#;
    program(&bench.folder.join("bin/gem"), &format!("#!/bin/sh\n{says}\n"));
    for folder in ["Sketchpad", "Sketchpad 2", "Other"] {
        fs::create_dir_all(bench.folder.join("home/Library/Application Support").join(folder)).unwrap();
    }
    fs::create_dir_all(bench.folder.join("project/here")).unwrap();
    let path = format!("{}:/usr/bin:/bin", at("bin"));
    let told = [("HOME", at("home")), ("PATH", path), ("PIPX_HOME", at("pipx"))];
    let engine = bench.engine_of(&told.each_ref().map(|(name, value)| (*name, value.as_str())), None);
    let short = |path: &str| path.replace(bench.folder.to_str().unwrap(), "");
    let goes = |line: &str, application: Option<&str>| {
        let commands = engine.words_of(&line.split(" && ").map(str::to_owned).collect::<Vec<_>>());
        let application = application.map(str::to_owned);
        let names = application.iter().cloned().collect();
        let command = commands.last().unwrap().clone().unwrap();
        let declared = [DeclaredAddon { command, application, names, identifier: None }];
        let fence = || Some(String::from("(version 1)(allow default)"));
        let may_open = |place: &OpenPlace| !place.path().ends_with("Sketchpad 2");
        let found = engine.of_addons(&commands, &bench.folder.join("project"), &declared, fence, may_open);
        let told = |(planned, to): (Option<PlannedCommand>, Destination)| {
            assert_eq!((to.work, to.leaves, to.loads), (Work::AddsOn, true, Some(Vec::new())));
            assert!(planned.iter().all(|command| to.words[0] == command.program && to.words[1..] == command.argv));
            let folders: Vec<_> = to.folders.iter().map(|folder| short(folder.to_str().unwrap())).collect();
            let writes: Vec<_> = to.writes.iter().map(|place| short(place.path())).collect();
            (planned.map(|command| short(command.cwd.to_str().unwrap())), to.manager, folders, writes)
        };
        found.into_iter().map(told).collect::<Vec<_>>()
    };
    let owned = |all: &[&str]| all.iter().map(|path| (*path).to_owned()).collect::<Vec<_>>();
    let one = |at: Option<&str>, manager: &str, folders: &[&str], writes: &[&str]| {
        vec![(at.map(str::to_owned), manager.to_owned(), owned(folders), owned(writes))]
    };
    let sketchpad = "/home/Library/Application Support/Sketchpad";
    let its = |at: Option<&str>, manager: &str| one(at, manager, &[sketchpad], &[sketchpad]);
    let project = Some("/project");
    assert_eq!(goes("bunx x install", Some("Sketchpad")), its(project, "bunx"));
    assert_eq!(goes(&format!("{} x", at("bin/bunx")), Some("Sketchpad")), its(project, "bunx"));
    assert_eq!(goes("cd here && tool-addon", Some("Sketchpad")), its(Some("/project/here"), "tool-addon"));
    assert_eq!(goes("cd \"$X\" && tool-addon", Some("Sketchpad")), its(None, "tool-addon"));
    let new = "/home/Library/Application Support/New One";
    assert_eq!(goes("bunx x", Some("New One")), one(project, "bunx", &[new], &[new]));
    assert_eq!(goes("bunx x", None), []);
    // It runs outside of every fence, whoever brings it.
    assert_eq!(goes("brew install --cask x", Some("Sketchpad")), []);
    let named = [sketchpad, "/project/made"];
    let line = format!("bunx x --to={} '--from={}/in'", at("project/made"), at(&sketchpad[1..]));
    assert_eq!(goes(&line, Some("Sketchpad")), one(project, "bunx", &named, &named));
    let of_pipx = ["/pipx", "/home/.local/bin", "/home/.local/share/man"];
    let all = [&of_pipx[..], &[sketchpad]].concat();
    assert_eq!(goes("pipx run x", Some("Sketchpad")), one(project, "pipx", &all, &all));
    assert_eq!(goes("pipx run x", None), one(project, "pipx", &of_pipx, &of_pipx));
    // Where it installs is told by that itself.
    assert_eq!(goes("pipx install x", Some("Sketchpad")), its(project, "pipx"));
    let gems: Vec<_> = IN_GEMS.into_iter().chain(["bin"]).map(|name| format!("/gems/{name}")).collect();
    let writes: Vec<_> = gems.iter().map(String::as_str).chain([sketchpad]).collect();
    assert_eq!(goes("gem exec x", Some("Sketchpad")), one(project, "gem", &["/gems", sketchpad], &writes));
}
