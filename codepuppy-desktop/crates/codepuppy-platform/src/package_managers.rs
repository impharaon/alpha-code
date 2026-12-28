//! The package managers that install what the user approved outside of the fence a shell is in
//! (`package-manager-execution.ts`).
//!
//! The engine asks before each command of a shell, and names what of it may leave. This process reads the command
//! itself, and lets out only what stands in it and the user agreed to. Where a package manager would run, the shell
//! then runs our helper, still in the fence: with a proof only that shell was given it asks this process for its
//! command, which this process starts, and passes on what goes in and comes out. So nothing a fenced process says
//! decides what runs. It is what the command named before, once, for a helper that is ours, below that very shell,
//! and only with a program the fence protects.

mod addons;
mod asked;
mod command;
mod destinations;
mod homebrew;
mod homes;
mod installer;
mod installs;
mod managers;
mod origins;
mod run;

#[cfg(target_os = "macos")]
mod claims;
#[cfg(not(target_os = "macos"))]
#[path = "package_managers/no_claims.rs"]
mod claims;

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde::{Deserialize, Serialize};

use crate::addon_runners::{AddonLaunch, AddonRunners};
use crate::crypto::{OsSecretSource, constant_time_eq, mint_token, sha256};
use crate::network::{ProxyUnread, UserProxy};
use crate::process::{EndState, TrackedGroup};
use crate::proxy::{LOOPBACK_HOSTS, NO_PROXY_VARIABLES, PROXY_VARIABLES};
pub use asked::ShellCommand;
use claims::{ClaimService, Peer, ProcessIdentity};
use destinations::Awaited;
pub use destinations::{Called, Destination, Landed, Work, may_write};
pub use homebrew::HomebrewInstallation;
pub use homes::{HOMEBREW, cargo_home, seek_places, tool_homes, tool_variables};
pub use managers::told_by_the_user;
use managers::{Manager, PUTS_ON_THE_PATH, is_run_by_the_application};
use run::{Left, Run};

/// How the helper begins the request for its command.
pub(crate) const PROCESS_REQUEST: &[u8] = b"POST /codepuppy/package-manager/process HTTP/1.1\r\n";

/// The environment of a process.
pub type Variables = BTreeMap<OsString, OsString>;

/// What a program of a shell command is, for which it may leave the fence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlannedKind {
    Homebrew,
    /// A command an installed extension declared.
    Addon,
    /// Another installer, for a program of the whole computer.
    Install,
}

/// A variable a command sets for its program alone.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Assignment {
    pub name: String,
    pub value: String,
}

/// One program of a shell command, as the engine read it (`PackageManagerPlannedNode`).
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlannedCommand {
    #[serde(rename = "nodeID")]
    pub node_id: String,
    pub kind: PlannedKind,
    pub program: String,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub assignments: Vec<Assignment>,
    /// The variables the command takes away from it.
    pub unset: Vec<String>,
}

impl PlannedCommand {
    /// `words` as a command that says just that runs them in `cwd`. `None` when there are none.
    fn alone(kind: PlannedKind, words: &[String], cwd: &Path) -> Option<Self> {
        let (program, argv) = words.split_first()?;
        Some(Self {
            node_id: String::new(),
            kind,
            program: program.clone(),
            argv: argv.to_vec(),
            cwd: cwd.to_path_buf(),
            assignments: Vec::new(),
            unset: Vec::new(),
        })
    }

    /// Whether all it does is to have the shells of the user find what its manager installed.
    pub fn puts_on_the_path(&self) -> bool {
        self.argv.iter().find(|word| !word.starts_with('-')).is_some_and(|word| word == PUTS_ON_THE_PATH)
    }
}

impl std::fmt::Debug for PlannedCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Its arguments and variables may hold secrets.
        f.debug_struct("PlannedCommand").field("node_id", &self.node_id).field("kind", &self.kind).finish()
    }
}

/// Why a package manager ends before its work is done (`PackageManagerCancelReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackageStop {
    Cancelled,
    Timeout,
    EngineDisconnected,
    AppQuitting,
}

/// What the package managers of one engine run with.
#[derive(Clone)]
pub struct PackageManagerSetup {
    /// Our helper, as it lies in the application.
    pub helper: PathBuf,
    /// The port of this computer the fence of the engine leaves open.
    pub port: u16,
    /// As they are now that the fence protects them.
    pub installations: Vec<HomebrewInstallation>,
    /// What brew runs with: the environment of the engine, with the caches of its tools.
    pub variables: Variables,
    /// The user's own, which an installer and an add-on run with: what they install is theirs, and what the tools of the
    /// engine keep is anybody's in a fence.
    pub own_variables: Variables,
    /// The proxy the user leaves through, asked for each time.
    pub user_proxy: fn() -> Result<Option<UserProxy>, ProxyUnread>,
    /// The programs of the application that run an add-on, asked for each time: `None` when it has none.
    pub addons: Arc<dyn Fn() -> Option<AddonRunners> + Send + Sync>,
}

/// What the engine writes the shell command with (`PackageManagerHelperLease`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageLease {
    pub execution_id: String,
    /// The programs this process runs, in the order of their proofs.
    pub nodes: Vec<String>,
    /// Whether [`EnginePackageManagers::finish`] says something of the installations of the command.
    pub awaited: bool,
    pub helper_service: String,
    pub helper: PathBuf,
    /// The proofs, a line each: what the shell alone may read.
    pub proofs: Redacted<String>,
}

/// The package managers of every engine that leaves through one proxy.
#[derive(Default)]
pub struct PackageManagers {
    engines: Mutex<Vec<Weak<Engine>>>,
}

impl PackageManagers {
    /// Runs the package managers of one engine from now on.
    pub fn open(&self, setup: PackageManagerSetup) -> io::Result<EnginePackageManagers> {
        let engine = Arc::new(Engine {
            service_name: format!("app.codepuppy.pm.{}.{}", std::process::id(), fresh_id()?),
            setup: with_the_folders_of_brew(setup),
            ledger: Mutex::new(Ledger { is_open: true, ..Ledger::default() }),
            changed: Condvar::new(),
        });
        let mut engines = self.engines.lock().unwrap_or_else(PoisonError::into_inner);
        engines.retain(|known| known.strong_count() > 0);
        engines.push(Arc::downgrade(&engine));
        Ok(EnginePackageManagers(engine))
    }

    /// Runs the program a helper asks for, over the connection of that helper.
    pub(crate) fn serve(&self, client: &TcpStream, received: &[u8]) {
        let engines: Vec<_> = {
            let engines = self.engines.lock().unwrap_or_else(PoisonError::into_inner);
            engines.iter().filter_map(Weak::upgrade).collect()
        };
        run::serve(client, received, |token| {
            engines.into_iter().find_map(|engine| {
                let granted = engine.ledger().authorizations.get(&token).cloned()?;
                Some((engine, granted))
            })
        });
    }
}

/// An app that is opened from its folder has the path of the system alone, and the engine's shell finds brew by what
/// the user's own shell files add. So the folders of the programs of `setup`'s installations are looked in last.
fn with_the_folders_of_brew(mut setup: PackageManagerSetup) -> PackageManagerSetup {
    let folders: Vec<_> = setup.installations.iter().map(HomebrewInstallation::programs).collect();
    for variables in [&mut setup.variables, &mut setup.own_variables] {
        let path = variables.get(&OsString::from("PATH")).cloned().unwrap_or_default();
        let mut all: Vec<_> = std::env::split_paths(&path).filter(|_| !path.is_empty()).collect();
        for folder in &folders {
            if !all.contains(folder) {
                all.push(folder.clone());
            }
        }
        if let Ok(all) = std::env::join_paths(all) {
            variables.insert("PATH".into(), all);
        }
    }
    setup
}

fn fresh_id() -> io::Result<String> {
    const DIGITS: usize = 32;
    let token = mint_token(&OsSecretSource)?;
    Ok(token.expose_secret().chars().take(DIGITS).collect())
}

/// The package managers of one engine. Dropped, it ends them.
pub struct EnginePackageManagers(Arc<Engine>);

impl std::fmt::Debug for EnginePackageManagers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ledger = self.0.ledger();
        f.debug_struct("EnginePackageManagers")
            .field("is_open", &ledger.is_open)
            .field("executions", &ledger.executions.len())
            .field("running", &ledger.running)
            .finish()
    }
}

impl Drop for EnginePackageManagers {
    fn drop(&mut self) {
        self.close(PackageStop::EngineDisconnected);
    }
}

impl EnginePackageManagers {
    /// What of `plan` stands in `command`, may leave, and starts with a program the fence protects. The rest stays in
    /// the fence.
    pub fn taken(&self, command: &ShellCommand<'_>, plan: Vec<PlannedCommand>) -> Vec<PlannedCommand> {
        self.bound(command.confirmed(plan, &self.0.setup.variables), command.is_open)
    }

    /// Those of `commands` that start with a program the fence protects, each with that. `is_open` says whether something
    /// in a fence may have had a hand in what is at a real path.
    pub fn bound(&self, commands: Vec<PlannedCommand>, is_open: &dyn Fn(&Path) -> bool) -> Vec<PlannedCommand> {
        commands.into_iter().filter_map(|command| self.0.bound(command, is_open)).collect()
    }

    /// Takes on `ours`, which may be none. An error when there is no service. `awaited` is what the
    /// command installs and changes: [`Self::finish`] says what came of it.
    pub fn authorize(&self, ours: Vec<PlannedCommand>, awaited: Vec<Destination>) -> io::Result<PackageLease> {
        let engine = &self.0;
        let mut lease = PackageLease {
            execution_id: fresh_id()?,
            nodes: Vec::new(),
            awaited: !awaited.is_empty(),
            helper_service: engine.service_name.clone(),
            helper: engine.setup.helper.clone(),
            proofs: Redacted::new(String::new()),
        };
        let mut nodes = BTreeMap::new();
        let mut proofs = String::new();
        for command in ours {
            let proof = mint_token(&OsSecretSource)?;
            proofs.push_str(proof.expose_secret());
            proofs.push('\n');
            lease.nodes.push(command.node_id.clone());
            nodes.insert(command.node_id.clone(), Node { command, state: NodeState::Pending(proof) });
        }
        lease.proofs = Redacted::new(proofs);
        if nodes.is_empty() && awaited.is_empty() {
            return Ok(lease);
        }
        let taken = || nodes.values().map(|node| &node.command);
        let awaited: Vec<_> = awaited.into_iter().map(|to| Awaited::begin(to, taken())).collect();
        let mut ledger = engine.ledger();
        if !ledger.is_open {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if ledger.service.is_none() && !nodes.is_empty() {
            let known = Arc::downgrade(engine);
            let answer = move |claim: &Claim, peer: &Peer| {
                known.upgrade().map_or(Grant::Refused(Refusal::Inactive), |engine| engine.grant(claim, peer))
            };
            let service = ClaimService::start(&engine.service_name, &engine.setup.helper, Arc::new(answer))?;
            ledger.service = Some(service);
        }
        ledger.executions.insert(lease.execution_id.clone(), Execution { nodes, shell: None });
        ledger.awaited.insert(lease.execution_id.clone(), awaited);
        Ok(lease)
    }

    /// The shell of `execution` is the process `pid`. `false` when nothing waits for that, or it has ended.
    pub fn bind(&self, execution: &str, pid: u32) -> bool {
        let mut ledger = self.0.ledger();
        let Some(execution) = ledger.executions.get_mut(execution).filter(|known| known.shell.is_none()) else {
            return false;
        };
        let identity = ProcessIdentity::of(pid);
        let group = identity.and_then(|_| TrackedGroup::of(pid));
        execution.shell = identity.zip(group);
        let is_bound = execution.shell.is_some();
        drop(ledger);
        self.0.changed.notify_all();
        is_bound
    }

    /// The shell of `execution` is given up for `reason`: so is what runs for it, and nothing more is started.
    pub fn cancel(&self, execution: &str, reason: PackageStop) {
        let ended = self.0.ledger().executions.remove(execution);
        ended.into_iter().for_each(|execution| execution.stop(reason));
        self.0.changed.notify_all();
    }

    /// The shell of `execution` has ended, and with it what still runs for it. Returns what came of its installations,
    /// also of a shell that was given up before.
    pub fn finish(&self, execution: &str) -> Vec<Landed> {
        self.cancel(execution, PackageStop::Cancelled);
        let awaited = self.0.ledger().awaited.remove(execution).unwrap_or_default();
        let mut landed: Vec<Landed> = Vec::new();
        for of in awaited.into_iter().filter_map(|awaited| awaited.landed(&self.0.setup.variables)) {
            // Two that go to one folder have the same to say of it.
            if !landed.iter().any(|known| (&known.folder, &known.programs) == (&of.folder, &of.programs)) {
                landed.push(of);
            }
        }
        landed
    }

    /// Ends everything that runs for this engine, the shells of its installations included: an engine that broke down
    /// ends none of them, and they would go on with the folders open that were opened for them. Nothing is started any
    /// more.
    pub fn close(&self, reason: PackageStop) {
        let (ended, shells, service) = {
            let mut ledger = self.0.ledger();
            ledger.is_open = false;
            ledger.awaited.clear();
            let ended = std::mem::take(&mut ledger.executions);
            let shells: Vec<_> = ended
                .values()
                .filter_map(|execution| {
                    let (id, group) = execution.shell.as_ref()?;
                    id.running()?;
                    Some(group.clone())
                })
                .collect();
            ledger.running += shells.len();
            (ended, shells, ledger.service.take())
        };
        ended.into_values().for_each(|execution| execution.stop(reason));
        self.0.changed.notify_all();
        drop(service);
        shells.into_iter().for_each(|shell| self.0.end(Left::Shell(shell)));
    }

    /// Whether everything that was started has ended, which is waited for until `within` has passed. What was told to
    /// end before and did not is told again.
    pub fn has_ended(&self, within: Duration) -> EndState {
        let deadline = Instant::now() + within;
        let mut ledger = self.0.ledger();
        let left = std::mem::take(&mut ledger.left);
        ledger.running += left.len();
        left.into_iter().for_each(|(left, _)| self.0.end(left));
        while ledger.running > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return EndState::StillThere;
            }
            ledger = self.0.changed.wait_timeout(ledger, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        ledger.left.iter().map(|(_, state)| *state).fold(EndState::Ended, EndState::and)
    }
}

/// What a helper brings to its command.
struct Claim {
    execution: String,
    node: String,
    proof: Redacted<String>,
}

/// What a helper is told.
enum Grant {
    /// It gets its command run on `port`.
    Delegated {
        port: u16,
        authorization: Redacted<String>,
    },
    /// It runs its command itself, in the fence.
    Fenced,
    Refused(Refusal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Unauthorized,
    Inactive,
    Consumed,
}

/// One engine, as long as something runs for it.
struct Engine {
    service_name: String,
    setup: PackageManagerSetup,
    ledger: Mutex<Ledger>,
    /// Something of the ledger changed.
    changed: Condvar,
}

#[derive(Default)]
struct Ledger {
    is_open: bool,
    /// Started for the first command that needs it.
    service: Option<ClaimService>,
    executions: BTreeMap<String, Execution>,
    /// The installations of a shell, until it has ended.
    awaited: BTreeMap<String, Vec<Awaited>>,
    /// By the digest of the authorization alone. It outlives its command, so that one who shows it again is told so.
    authorizations: BTreeMap<Sha256Digest, Granted>,
    /// How many processes run.
    running: usize,
    /// Those that were told to end and are not known to have.
    left: Vec<(Left, EndState)>,
}

#[derive(Clone)]
struct Granted {
    execution: String,
    node: String,
}

/// The shell of one command.
struct Execution {
    nodes: BTreeMap<String, Node>,
    /// The shell itself, once the engine has started it, with its verified group identity.
    shell: Option<(ProcessIdentity, TrackedGroup)>,
}

impl Execution {
    fn stop(self, reason: PackageStop) {
        for node in self.nodes.into_values() {
            if let NodeState::Requested(run) = node.state {
                run.stop(reason);
            }
        }
    }
}

struct Node {
    command: PlannedCommand,
    state: NodeState,
}

enum NodeState {
    /// Until the one who has this proof comes.
    Pending(Redacted<String>),
    /// Its helper is authorized.
    Claimed,
    /// Its helper has asked for it.
    Requested(Arc<Run>),
    /// It ran, or will never.
    Over,
}

/// How a program is started.
struct Launch {
    executable: PathBuf,
    args: Vec<OsString>,
    variables: Variables,
}

impl Engine {
    fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Decides about the claim of `peer`, which is our helper. It waits until the engine has said which process the
    /// shell is. A wrong claim takes nothing away from the right one.
    fn grant(&self, claim: &Claim, peer: &Peer) -> Grant {
        let mut ledger = self.ledger();
        let shell = loop {
            let Some(execution) = ledger.executions.get(&claim.execution) else {
                return Grant::Refused(Refusal::Inactive);
            };
            let proof = match execution.nodes.get(&claim.node).map(|node| &node.state) {
                None => return Grant::Refused(Refusal::Unauthorized),
                Some(NodeState::Pending(proof)) => proof,
                Some(_) => return Grant::Refused(Refusal::Consumed),
            };
            if !constant_time_eq(proof.expose_secret().as_bytes(), claim.proof.expose_secret().as_bytes()) {
                return Grant::Refused(Refusal::Unauthorized);
            }
            if let Some((shell, _)) = execution.shell.as_ref() {
                break *shell;
            }
            ledger = self.changed.wait(ledger).unwrap_or_else(PoisonError::into_inner);
        };
        let Some(node) = ledger.executions.get_mut(&claim.execution).and_then(|known| known.nodes.get_mut(&claim.node))
        else {
            return Grant::Refused(Refusal::Inactive);
        };
        if !shell.is_above(peer) {
            return Grant::Refused(Refusal::Unauthorized);
        }
        // Something else may lie there by now.
        if node.command.kind != PlannedKind::Addon && !self.can_start(&node.command) {
            node.state = NodeState::Over;
            return Grant::Fenced;
        }
        let Ok(authorization) = mint_token(&OsSecretSource) else { return Grant::Refused(Refusal::Unauthorized) };
        node.state = NodeState::Claimed;
        let granted = Granted { execution: claim.execution.clone(), node: claim.node.clone() };
        ledger.authorizations.insert(sha256(authorization.expose_secret().as_bytes()), granted);
        Grant::Delegated { port: self.setup.port, authorization }
    }

    /// `command` with the program it starts, `None` when that is not one the fence protects.
    fn bound(&self, mut command: PlannedCommand, is_open: &dyn Fn(&Path) -> bool) -> Option<PlannedCommand> {
        if command.kind != PlannedKind::Addon {
            let can_start = self.can_start(&command);
            if command.kind == PlannedKind::Install && origins::is_anybodys(&command.cwd, is_open) {
                // It takes what lies where it starts for what it is asked to install.
                command.cwd = PathBuf::from("/");
            }
            return can_start.then_some(command);
        }
        let is_ours = is_run_by_the_application(&command.program);
        let mut variables = self.variables(&command, None);
        if !is_ours {
            // What the shell finds first may have been put there by anybody in the fence.
            let found = homebrew::first_executable(&command.program, &command.cwd, &variables)?;
            command.program = found.to_str()?.to_owned();
        }
        // So may what a Python finds in the home of the user, and what it starts by a name: that is looked for there last.
        let mut told = vec![("PYTHONNOUSERSITE", "1".to_owned())];
        if let Some(path) = variables.get(OsStr::new("PATH")).filter(|path| !path.is_empty()) {
            told.push(("PATH", origins::with_the_kept_first(path, is_open)?));
        }
        command.assignments.extend(told.into_iter().map(|(name, value)| Assignment { name: name.to_owned(), value }));
        variables = self.variables(&command, None);

        let is_of_anybody = |word: &String| {
            let named = origins::named_by(word, &command.cwd, !is_ours);
            named.iter().any(|path| origins::is_anybodys(&command.cwd.join(path), is_open))
        };
        let words = || [&command.program].into_iter().chain(&command.argv).cloned().collect();
        let is_kept = !command.argv.iter().any(is_of_anybody)
            && (is_ours || !origins::is_run_by_anybody(words(), &command.cwd, &variables, is_open));
        is_kept.then_some(command)
    }

    /// Whether the installation `words` of `manager` runs outside the fence when a command says just that.
    fn runs(&self, manager: &Manager, words: &[String], cwd: &Path) -> bool {
        let kind = if manager.name() == "brew" { PlannedKind::Homebrew } else { PlannedKind::Install };
        PlannedCommand::alone(kind, words, cwd).is_some_and(|command| self.can_start(&command))
    }

    fn can_start(&self, command: &PlannedCommand) -> bool {
        self.launch(command, None).is_some()
    }

    /// How `command` is started, `None` when it stays in the fence. `proxy` is the one the user leaves through.
    fn launch(&self, command: &PlannedCommand, proxy: Option<&UserProxy>) -> Option<Launch> {
        let variables = self.variables(command, proxy);
        let PlannedCommand { program, argv, cwd, .. } = command;
        let installations = &self.setup.installations;
        let executable = match command.kind {
            PlannedKind::Install => return installer::installer(program, argv, cwd, &variables, installations),
            PlannedKind::Homebrew => homebrew::brew(program, cwd, &variables, installations)?,
            PlannedKind::Addon if is_run_by_the_application(program) => {
                let AddonLaunch { executable, args, variables } =
                    (self.setup.addons)()?.launch(program, argv, variables)?;
                return Some(Launch { executable, args, variables });
            }
            PlannedKind::Addon => PathBuf::from(program),
        };
        Some(Launch { executable, args: argv.iter().map(OsString::from).collect(), variables })
    }

    /// What the shell would hand over to `command`, without what is the shell's or the fence's own.
    fn variables(&self, command: &PlannedCommand, proxy: Option<&UserProxy>) -> Variables {
        let is_brew = command.kind == PlannedKind::Homebrew;
        let mut all = if is_brew { &self.setup.variables } else { &self.setup.own_variables }.clone();
        for name in PROXY_VARIABLES.iter().chain(&NO_PROXY_VARIABLES) {
            all.remove(&OsString::from(name));
        }
        if let Some(UserProxy { url, .. }) = proxy {
            for name in ["HTTP_PROXY", "HTTPS_PROXY"] {
                all.insert(name.into(), url.expose_secret().into());
            }
        }
        let bypass = proxy.into_iter().flat_map(|proxy| proxy.bypass.iter().map(String::as_str));
        let direct = [LOOPBACK_HOSTS].into_iter().chain(bypass).collect::<Vec<_>>().join(",");
        all.extend(NO_PROXY_VARIABLES.map(|name| (name.into(), direct.clone().into())));
        for name in &command.unset {
            all.remove(&OsString::from(name));
        }
        all.extend(command.assignments.iter().map(|Assignment { name, value }| (name.into(), value.into())));
        all.retain(|name, _| !is_a_shells(&name.to_string_lossy()));
        all
    }
}

/// Whether a shell reads `name` to change what it runs, or the helper does.
fn is_a_shells(name: &str) -> bool {
    ["BASH_ENV", "ENV", "SHELLOPTS", "BASHOPTS", "PS4"].contains(&name)
        || name.starts_with("BASH_FUNC_")
        || name.starts_with("CODEPUPPY_PACKAGE_MANAGER_")
}

/// Where a helper lies beside the module of the fence.
pub fn helper_beside(fence_addon: &Path) -> PathBuf {
    fence_addon.with_file_name("codepuppy-package-manager")
}
