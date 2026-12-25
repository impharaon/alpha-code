//! With the helper of the application, built here from its source, and a stand-in for brew in a folder of each test.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::thread;

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};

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
        let proxy = || {
            let url = Redacted::new(String::from("http://127.0.0.1:9"));
            Some(UserProxy { url, bypass: vec![String::from("intranet.example")] })
        };
        let engines = [("PATH", path), ("SET", "engine"), ("DROPPED", "yes"), ("BASH_ENV", "/x")];
        let setup = PackageManagerSetup {
            helper: helper().to_path_buf(),
            port: self.server.port(),
            installations: vec![self.installation.clone()],
            variables: variables(&engines),
            own_variables: variables(&[("PATH", path), ("SET", "user")]),
            user_proxy: proxy,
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
    let asked = ShellCommand { text: &text, shell: "/bin/sh", cwd: &cwd, approved: &[words], declared, is_open };
    engine.authorize(&asked, vec![command], Vec::new())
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
    assert!(engine.has_ended(Duration::ZERO));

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
    program(&script("pipx"), "#!/bin/sh\necho \"$0 $* $SET $PATH $PYTHONNOUSERSITE\"\n");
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
    let lease = install(&["pipx", "install", "black"]);
    let shell = shell(&lease, &proof(&lease, 0), &["pipx", "install", "black"]);
    assert!(engine.bind(&lease.execution_id, shell.id()));
    let expected = format!("{} install black user /usr/bin 1\n", script("pipx").display());
    assert_eq!(ended(shell), (expected, String::new(), Some(0)));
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
        !engine.authorize(&asked, vec![command], Vec::new()).unwrap().nodes.is_empty()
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
        engine.authorize(&asked, vec![command], Vec::new()).unwrap().nodes.len()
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

/// `uvx` and `npx` are those of the application, so that an extension installs on a computer that has neither.
#[test]
fn the_installation_an_extension_declares_runs_on_the_programs_of_the_application() {
    let bench = Bench::new("runners", TELLS);
    let [uvx, node, npx_cli, pythons] =
        ["uvx", "node", "npx-cli.js", "pythons"].map(|name| bench.folder.join("application").join(name));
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
        format!("args {} {}", npx_cli.display(), from_npx[1..].join(" ")),
    ];
    let runners = AddonRunners { uvx, node, npx_cli, python: None, pythons };
    let engine = bench.engine_with("/usr/bin:/bin", Some(runners));
    assert_eq!([&from_uvx, &from_npx].map(|words| runs(&engine, words)), expected.map(|said| (said, Some(7))));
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
        assert!(!engine.has_ended(Duration::ZERO));
        engine.cancel(&lease.execution_id, reason);
        assert!(engine.has_ended(LONG));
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
    assert!(engine.has_ended(LONG));
    assert_eq!(pids.iter().filter(|pid| runs(pid)).count(), 0);
}

#[test]
fn an_engine_that_is_closed_ends_its_own_commands_and_no_others() {
    let bench = Bench::new("close", STAYS);
    let (closed, kept) = (bench.engine(), bench.engine());
    let (lease, shell, pids) = bench.staying(&closed);
    let (_other, mut other_shell, others) = bench.staying(&kept);
    closed.close(PackageStop::AppQuitting);
    assert!(closed.has_ended(LONG));
    assert_eq!(pids.iter().filter(|pid| runs(pid)).count(), 0);
    assert!(others.iter().all(|pid| runs(pid)));
    assert_eq!(ended(shell).2, Some(126));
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
