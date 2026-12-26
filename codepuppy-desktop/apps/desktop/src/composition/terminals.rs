//! The user's own terminals (ADR-051#sandbox): a shell runs inside a fence like the engine's and
//! leaves this computer through a policy proxy, as it does in the published desktop. It writes the
//! folder it was opened in, what the user granted, its history and what their tools keep outside of
//! every project, and asks about a destination nobody set up.
//!
//! Only macOS has such a fence (EP-13). Everywhere else a terminal goes the way its user set up, their
//! own proxy included: a policy proxy that nothing keeps a program to would only take that way away.

use std::io;
use std::path::Path;
use std::sync::Arc;

use codepuppy_contracts::entities::{CanonicalDirectory, ServerOwner};
use codepuppy_contracts::layout::ResolvedDataLayout;
use codepuppy_permissions::rules::{AccountPartition, PolicyPartition, WorkspacePartition};
use codepuppy_platform::proxy::proxy_variables;
use codepuppy_platform::pty::{SessionTerms, SystemPtySupervisor};
use codepuppy_platform::{
    FencePolicySpec, HostTarget, PtyError, compile_seatbelt_profile, directory_identity, host_target, restat_within,
    user_home,
};
use codepuppy_storage::{PolicyJsonStores, ProjectsFileStore};
use codepuppy_workspace::{DirectoryRequest, IdentityOptions, resolve_location};

use super::account_link::AccountLink;
use super::egress::{EngineEgress, WayOut};
use super::free_places::tool_variables;
use super::local::{FOLDERS_ANSWER, LexicalWorkspaces, data_root_fence};

/// What zsh, the system's login shell, writes of its history: the file, the one it replaces it with
/// and the lock of both (row W8 of `packages/ext/host/main/process-fence-profile.ts`).
const SHELL_HISTORY: [&str; 3] = [".zsh_history", ".zsh_history.new", ".zsh_history.LOCK"];

/// The real folder `path` names; its own spelling while there is none.
fn real(path: &Path) -> Result<CanonicalDirectory, PtyError> {
    let real = directory_identity(path).map_or_else(|_| path.to_path_buf(), |identity| identity.canonical);
    CanonicalDirectory::new(real.to_string_lossy().into_owned()).map_err(|_| refused())
}

const fn refused() -> PtyError {
    PtyError::Spawn(io::ErrorKind::InvalidInput)
}

/// The terms of a shell of `target` in `folder`, whose way out is `way_out` and whose history lies in
/// `home`. `start` makes the fence everything of this data root starts from, around a scratch folder.
fn terms(
    target: HostTarget,
    home: Option<&Path>,
    folder: &Path,
    way_out: Option<&WayOut>,
    start: impl FnOnce(CanonicalDirectory) -> Option<FencePolicySpec>,
) -> Result<SessionTerms, PtyError> {
    if target != HostTarget::MacOs {
        return Ok(SessionTerms::default());
    }
    // A shell starts in its folder: where that does not answer there is nothing to start, now or later.
    let answer = folder.to_str().and_then(|folder| restat_within(&[folder], FOLDERS_ANSWER).pop());
    if answer.is_some_and(|answer| answer.is_none()) {
        return Err(PtyError::Spawn(io::ErrorKind::TimedOut));
    }
    let folder = real(folder)?;
    let mut spec = start(folder.clone()).ok_or_else(refused)?;
    spec.writable_roots.push(folder);
    spec.writable_roots.extend(home.into_iter().flat_map(|home| {
        let of_shell = |file| CanonicalDirectory::new(home.join(file).to_string_lossy().into_owned()).ok();
        SHELL_HISTORY.into_iter().filter_map(of_shell)
    }));
    spec.loopback_egress_proxy_port = way_out.map(|out| out.port);
    let proxied = way_out.map(|out| proxy_variables(out.port, Some(&out.credential))).unwrap_or_default();
    let tools = spec.desktop_data_root.as_ref().zip(home).map(|(data_root, home)| tool_variables(data_root, home));
    let env = proxied.into_iter().map(|(name, value)| (name.into(), value.into()));
    let env = env.chain(tools.unwrap_or_default().into_iter().map(|(name, value)| (name.into(), value.into())));
    let env = env.collect();
    let fence = compile_seatbelt_profile(&spec).map_err(|_| refused())?;
    Ok(SessionTerms { fence: Some(fence), env })
}

/// The policy partitions a terminal in `folder` takes granted folders from: user-global grants and
/// grants for its own project (both desktop and engine project identities), never another project's.
fn terminal_partitions(account: &AccountPartition, folder: &CanonicalDirectory) -> Vec<PolicyPartition> {
    let mut partitions = vec![PolicyPartition { account: account.clone(), workspace: WorkspacePartition::UserGlobal }];
    let request = DirectoryRequest { owner: ServerOwner::Managed, endpoint: None, raw: folder.as_str().to_owned() };
    if let Ok(location) = resolve_location(&LexicalWorkspaces, &request, IdentityOptions::default())
        && let Ok(project_id) = location.project_id()
    {
        partitions.push(PolicyPartition {
            account: account.clone(),
            workspace: WorkspacePartition::Project { project_id },
        });
    }
    if let Some(project_id) = codepuppy_engine::project_of(folder) {
        let engine = PolicyPartition {
            account: account.clone(),
            workspace: WorkspacePartition::Project { project_id },
        };
        if !partitions.contains(&engine) {
            partitions.push(engine);
        }
    }
    partitions
}

/// The terminals of this data root, each with the folders granted to its own project (and user-global)
/// for the account that is signed in as it opens, plus the projects of the user. Nothing is looked at
/// before the first one does.
pub(super) fn terminals(
    layout: ResolvedDataLayout,
    policy: PolicyJsonStores,
    projects: ProjectsFileStore,
    account: Arc<AccountLink>,
    egress: Arc<EngineEgress>,
) -> SystemPtySupervisor {
    SystemPtySupervisor::new(move |folder| {
        let way_out = egress.terminals_way_out().map_err(|_| PtyError::Spawn(io::ErrorKind::NetworkUnreachable))?;
        let home = user_home().ok();
        terms(host_target(), home.as_deref(), folder, way_out.as_ref(), |scratch| {
            let partitions = terminal_partitions(&account.policy_partition(), &scratch);
            let folders = [policy.folders_in(&partitions), projects.folders()].concat();
            data_root_fence(&layout, &folders, real(layout.root()).ok()?, scratch)
        })
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod tests {
    use std::ffi::OsString;
    use std::io::Read;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use codepuppy_contracts::entities::ApprovalScope;
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, LayoutKey};
    use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, Redacted, ResourceLease};
    use codepuppy_permissions::directory_fence::{DirectoryApprovalPorts, folder_rule};
    use codepuppy_permissions::rules::{AccountPartition, SavedAt};
    use codepuppy_platform::{ManagedChild, ProcessSpec, PtySessionHandle, PtySessionSpec, PtySize, PtySupervisor};

    use super::super::PlatformWriteHardening;
    use super::super::local::{LocalDirectoryApprovals, data_root_fence_of};
    use super::*;

    /// EP-13: only macOS has a fence that leaves no other way out, so only there is a terminal sent
    /// through the policy proxy.
    #[test]
    fn a_terminal_outside_macos_is_given_no_proxy_and_no_fence() {
        let way_out = WayOut { port: 47011, credential: Redacted::new(String::from("lease")) };
        for target in [HostTarget::Windows, HostTarget::Linux, HostTarget::Other] {
            let given = terms(target, None, Path::new("/project"), Some(&way_out), |_| panic!("no fence")).unwrap();
            assert!(given.fence.is_none(), "{target:?}");
            assert_eq!(given.env, Vec::new(), "{target:?} keeps the proxy its user set up");
        }
    }

    #[test]
    fn a_terminal_of_macos_leaves_only_through_the_policy_proxy() {
        let way_out = WayOut { port: 47011, credential: Redacted::new(String::from("lease")) };
        let folder = CanonicalDirectory::new("/project").unwrap();
        let spec = FencePolicySpec {
            writable_roots: Vec::new(),
            free_places: Vec::new(),
            engine_storage: Vec::new(),
            scratch: folder,
            protected: Vec::new(),
            desktop_data_root: None,
            credential_stores: Vec::new(),
            loopback_egress_proxy_port: None,
            unix_sockets: Vec::new(),
            office_sockets: None,
        };
        let given = terms(HostTarget::MacOs, None, Path::new("/project"), Some(&way_out), |_| Some(spec)).unwrap();
        assert!(given.fence.is_some());
        let sent = |name: &str| given.env.iter().find(|(known, _)| known == name).map(|(_, value)| value.clone());
        assert_eq!(sent("HTTPS_PROXY"), Some(OsString::from("http://cp:lease@127.0.0.1:47011")));
    }

    const LONG: Duration = Duration::from_secs(20);

    /// Runs one line of `sh` and returns what it printed. Only adapters touch files, so the system's
    /// own tools do it here.
    pub(in crate::composition) fn sh(line: &str, at: &Path) -> String {
        let spec = ProcessSpec::new("/bin/sh", "/").arg("-c").arg(line).arg("sh").arg(at);
        let mut child = ManagedChild::spawn(&spec.inherit_env(&["PATH"])).unwrap();
        let mut printed = String::new();
        child.take_stdout().unwrap().read_to_string(&mut printed).unwrap();
        printed
    }

    /// Types `line` in a terminal and returns the text up to `end`, which the line itself does not say.
    fn ask(terminals: &SystemPtySupervisor, session: PtySessionHandle, line: &str, end: &str) -> String {
        assert!(!line.contains(end));
        terminals.write(session, format!("{line}\r").as_bytes()).unwrap();
        let deadline = Instant::now() + LONG;
        let mut read = Vec::new();
        loop {
            let chunks = terminals.take_output(session).unwrap();
            read.extend(chunks.into_iter().flat_map(|chunk| chunk.bytes));
            let text = String::from_utf8_lossy(&read).into_owned();
            if text.contains(end) {
                return text;
            }
            assert!(Instant::now() < deadline, "no {end:?} after {line:?} in {text:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// EP-12: the terminals and the engine are fenced from one protected list and one record of what was
    /// granted. The record is read anew for each terminal and never changes one that runs.
    #[test]
    fn a_terminal_opened_after_a_grant_writes_there_and_a_running_one_keeps_its_scope_and_process() {
        if host_target() != HostTarget::MacOs {
            return;
        }
        // Beside the test itself: every fence leaves the system's temporary folders open.
        let beside = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let make =
            "cd \"$1\" && cd \"$(mktemp -d ./cp-terminals.XXXXXX)\" && mkdir home data project granted && pwd -P";
        let base = PathBuf::from(sh(make, &beside).trim_end());
        assert!(base.is_absolute() && base != beside);
        let [home, data, project, granted] = ["home", "data", "project", "granted"].map(|name| base.join(name));

        let root = DataRoot::new(data).unwrap();
        let layout = codepuppy_storage::resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root });
        let layout = layout.unwrap();
        let credentials = layout.path(LayoutKey::Credentials).to_path_buf();
        let npm = layout.path(LayoutKey::PackageManagers).join("npm/cache");
        sh("mkdir -p \"$1\" && printf cp-secret-7f3a >\"$1/token\"", &credentials);
        let shell_env = layout.path(LayoutKey::ShellEnv).to_path_buf();
        sh("mkdir -p \"$(dirname \"$1\")\" && printf cp-secret-7f3a >\"$1\"", &shell_env);
        let policy = PolicyJsonStores::new(&layout, Arc::new(PlatformWriteHardening));

        let (own, stores) = (home.clone(), policy.clone());
        let terminals = SystemPtySupervisor::new(move |folder| {
            terms(HostTarget::MacOs, Some(&own), folder, None, |scratch| {
                let (root, folders) = (real(layout.root()).ok()?, stores.folders_of(&AccountPartition::Anonymous));
                data_root_fence_of(&layout, &folders, root, scratch, Some(&own), None)
            })
        });
        let open = |id: u64| {
            let lease = ResourceLease {
                lease_id: LeaseId::new(id),
                owner: LeaseOwner::Application,
                generation: LeaseGeneration::new(1),
            };
            let env = [("PATH", OsString::from("/usr/bin:/bin")), ("HOME", home.clone().into_os_string())];
            let spec = PtySessionSpec {
                program: PathBuf::from("/bin/sh"),
                args: Vec::new(),
                working_dir: project.clone(),
                env: env.map(|(name, value)| (OsString::from(name), value)).to_vec(),
                size: PtySize { columns: 240, rows: 30 },
            };
            terminals.open(&lease, &spec).unwrap()
        };
        let writes = |session, file: &Path| {
            let line =
                format!("(echo x >>'{}') 2>/dev/null && echo wrote=$((0+1)). || echo kept=$((0+1)).", file.display());
            let text = ask(&terminals, session, &line, "=1.");
            text.contains("wrote=1.")
        };
        let process = |session| {
            let text = ask(&terminals, session, "echo \"pid=$$.\"; echo said=$((0+1)).", "said=1.");
            let pid = text.lines().find_map(|line| line.strip_prefix("pid=")?.strip_suffix('.')?.parse::<u32>().ok());
            pid.unwrap_or_else(|| panic!("no process id in {text:?}"))
        };

        let first = open(1);
        let runs_as = process(first);
        assert!(writes(first, &project.join("note")));
        assert!(!writes(first, &granted.join("early")), "nobody granted that folder yet");
        // What the tools of the user write they write from here too, and the package managers find their caches.
        assert!(writes(first, &home.join(".npmrc")) && writes(first, &home.join(".gitconfig")));
        let line = "echo \"to=$npm_config_cache.\"; mkdir -p \"$npm_config_cache/x\" && echo made=$((0+1)).";
        let caches = ask(&terminals, first, line, "made=1.");
        assert!(caches.replace(['\r', '\n'], "").contains(&format!("to={}.", npm.display())), "{caches}");
        // An office program that is started here finds the socket it does not start without, as in an engine.
        let listen =
            "socket(S, AF_UNIX, SOCK_STREAM, 0) && bind(S, sockaddr_un($ARGV[0])) && unlink($ARGV[0]) or exit 1";
        let at = "/private/tmp/OSL_PIPE_$(id -u)_SingleOfficeIPC_$(printf %x $$)";
        let line = format!("perl -MSocket -e '{listen}' \"{at}\" && echo listens=$((0+1)).; echo asked=$((0+1)).");
        let told = ask(&terminals, first, &line, "asked=1.");
        assert!(told.contains("listens=1."), "{told}");

        let grant = LocalDirectoryApprovals { stores: &policy, account: None };
        let rule = folder_rule(&real(&granted).unwrap(), SavedAt::parse("2026-12-24").unwrap());
        grant.persist_folder_rule(&ApprovalScope::User, &rule).unwrap();
        let second = open(2);
        assert!(writes(second, &granted.join("late")), "a terminal opened after the grant writes there");
        assert!(!writes(first, &granted.join("late")), "a running one keeps the scope it started with");
        assert_eq!(process(first), runs_as, "and its process");

        // The whole home is granted, and what is protected in it stays as it is.
        let rule = folder_rule(&real(&home).unwrap(), SavedAt::parse("2026-12-24").unwrap());
        grant.persist_folder_rule(&ApprovalScope::User, &rule).unwrap();
        sh("mkdir -p \"$1/.local/bin\" && printf kept >\"$1/.local/bin/codepuppy\"", &home);
        let third = open(3);
        assert!(writes(third, &home.join(".local/bin/other")));
        let attempts = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/support/attempts.sh");
        for file in [".local/bin/codepuppy", ".config/opencode/opencode.json", ".zsh_sessions/two", ".zcompdump-two"] {
            let file = home.join(file);
            sh("mkdir -p \"$(dirname \"$1\")\" && printf kept >\"$1\"", &file);
            let line = format!("/bin/sh '{attempts}' '{}' '{}'", file.display(), home.display());
            let said = ask(&terminals, third, &line, "tried=1.");
            assert!(said.contains("held: kept") && !said.contains("got through"), "{said}");
        }

        for session in [first, second, third] {
            for file in [".zsh_sessions/one", ".zcompdump", ".zcompdump-host-5.9.zwc"] {
                sh("mkdir -p \"$1/.zsh_sessions\"", &home);
                assert!(!writes(session, &home.join(file)), "{file} runs outside of the fence");
            }
            assert!(writes(session, &home.join(".zsh_history")));
            assert!(!writes(session, &credentials.join("token")));
            let read = format!("cat '{}/token' '{}'; echo read=$((0+1)).", credentials.display(), shell_env.display());
            let shown = ask(&terminals, session, &read, "read=1.");
            assert!(!shown.contains("cp-secret-7f3a"), "{shown}");
        }

        // What the system starts for the user is open like any folder; what it starts this application by is not.
        let jobs = home.join("Library/LaunchAgents");
        sh("mkdir -p \"$1\"", &jobs);
        let own = jobs.join("com.tide.codepuppy.wake.automations.plist");
        let rule = folder_rule(&real(&jobs).unwrap(), SavedAt::parse("2026-12-24").unwrap());
        grant.persist_folder_rule(&ApprovalScope::User, &rule).unwrap();
        let session = open(4);
        for another in ["com.example.sync.plist", "com.tide.codepuppy.plist", "com.tide.codepuppy.wake-me.plist"] {
            assert!(writes(session, &jobs.join(another)), "{another}");
        }
        assert!(!writes(session, &own), "a job of ours that is not there yet");
        sh("printf kept >\"$1\"", &own);
        assert!(!writes(session, &own));
        let away = format!("mv '{0}' '{0}.away' 2>/dev/null; echo tried=$((0+1)).", own.display());
        ask(&terminals, session, &away, "tried=1.");
        assert_eq!(sh("cat \"$1\"", &own), "kept");
        assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);
        sh("rm -rf \"$1\"", &base);
    }

    /// Item 9: a folder granted to Project A must open only in Project A's terminal, never in Project B's;
    /// a user-global grant opens in both.
    #[test]
    fn a_folder_granted_to_one_project_is_not_open_in_another_projects_terminal() {
        use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};
        use codepuppy_platform::OsSecretSource;
        use codepuppy_platform::proxy::{EgressProxyHost, ProxyFence};

        if host_target() != HostTarget::MacOs {
            return;
        }
        let beside = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let make =
            "cd \"$1\" && cd \"$(mktemp -d ./cp-term-scope.XXXXXX)\" && mkdir data project_a project_b granted_a granted_user && pwd -P";
        let base = PathBuf::from(sh(make, &beside).trim_end());
        assert!(base.is_absolute() && base != beside);
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                sh("rm -rf \"$1\"", &self.0);
            }
        }
        let _cleanup = Cleanup(base.clone());
        let [data, project_a, project_b, granted_a, granted_user] =
            ["data", "project_a", "project_b", "granted_a", "granted_user"].map(|name| base.join(name));

        let root = DataRoot::new(data).unwrap();
        let layout = codepuppy_storage::resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root }).unwrap();
        let hardening = Arc::new(PlatformWriteHardening);
        let policy = PolicyJsonStores::new(&layout, hardening.clone());
        let projects = ProjectsFileStore::new(&layout, hardening);
        let account = Arc::<AccountLink>::default();
        let fence = ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
        let egress = Arc::new(EngineEgress::new(Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence)), None));

        let dir_a = real(&project_a).unwrap();
        let project_a_id = resolve_location(
            &LexicalWorkspaces,
            &DirectoryRequest { owner: ServerOwner::Managed, endpoint: None, raw: dir_a.as_str().to_owned() },
            IdentityOptions::default(),
        )
        .unwrap()
        .project_id()
        .unwrap();
        let grant = LocalDirectoryApprovals { stores: &policy, account: None };
        let at = SavedAt::parse("2026-12-25").unwrap();
        grant
            .persist_folder_rule(
                &ApprovalScope::Project { project_id: project_a_id, workspace_key: String::from("wsp_a") },
                &folder_rule(&real(&granted_a).unwrap(), at.clone()),
            )
            .unwrap();
        grant.persist_folder_rule(&ApprovalScope::User, &folder_rule(&real(&granted_user).unwrap(), at)).unwrap();

        let supervisor = terminals(layout, policy, projects, account, egress);
        let open = |id: u64, dir: &Path| {
            let lease = ResourceLease {
                lease_id: LeaseId::new(id),
                owner: LeaseOwner::Application,
                generation: LeaseGeneration::new(1),
            };
            let spec = PtySessionSpec {
                program: PathBuf::from("/bin/sh"),
                args: Vec::new(),
                working_dir: dir.to_path_buf(),
                env: vec![(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))],
                size: PtySize { columns: 240, rows: 30 },
            };
            supervisor.open(&lease, &spec).unwrap()
        };
        let writes = |session, file: &Path| {
            let line =
                format!("(echo x >>'{}') 2>/dev/null && echo wrote=$((0+1)). || echo kept=$((0+1)).", file.display());
            ask(&supervisor, session, &line, "=1.").contains("wrote=1.")
        };

        let term_a = open(1, &project_a);
        let term_b = open(2, &project_b);
        let a_writes_own = writes(term_a, &granted_a.join("ok"));
        let b_writes_a = writes(term_b, &granted_a.join("leak"));
        let a_writes_user = writes(term_a, &granted_user.join("ok-a"));
        let b_writes_user = writes(term_b, &granted_user.join("ok-b"));
        assert_eq!(supervisor.shutdown(Instant::now() + LONG), 0);

        assert!(a_writes_own, "project A terminal must write its own granted folder");
        assert!(!b_writes_a, "project B terminal must not write a folder granted only to project A");
        assert!(a_writes_user, "project A terminal must write user-global granted folder");
        assert!(b_writes_user, "project B terminal must write user-global granted folder");
    }

    /// Repair Item 1: "Always" on a read-outside card must never open the folder (or its wider `save` root)
    /// for writing in a real macOS terminal fence or in another project's engine fence.
    #[test]
    fn read_outside_always_allow_never_opens_folder_for_writing_in_terminal_or_other_project_engine() {
        use codepuppy_contracts::entities::{AccountEpoch, CanonicalToolId, EngineGeneration, ToolOrigin};
        use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts};
        use codepuppy_permissions::partitions::partitions_of;
        use codepuppy_permissions::{RememberBasis, RememberPlan, remember_plan};
        use codepuppy_platform::OsSecretSource;
        use codepuppy_platform::proxy::{EgressProxyHost, ProxyFence};

        if host_target() != HostTarget::MacOs {
            return;
        }
        let beside = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let make = "cd \"$1\" && cd \"$(mktemp -d ./cp-term-read-only.XXXXXX)\" && mkdir -p data project_a project_b outside_root/sub && pwd -P";
        let base = PathBuf::from(sh(make, &beside).trim_end());
        assert!(base.is_absolute() && base != beside);
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                sh("rm -rf \"$1\"", &self.0);
            }
        }
        let _cleanup = Cleanup(base.clone());
        let [data, project_a, project_b, outside_root] =
            ["data", "project_a", "project_b", "outside_root"].map(|name| base.join(name));
        let outside_sub = outside_root.join("sub");

        let root = DataRoot::new(data).unwrap();
        let layout =
            codepuppy_storage::resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root }).unwrap();
        let hardening = Arc::new(PlatformWriteHardening);
        let policy = PolicyJsonStores::new(&layout, hardening.clone());
        let projects = ProjectsFileStore::new(&layout, hardening);
        let account = Arc::<AccountLink>::default();
        let fence = ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
        let egress = Arc::new(EngineEgress::new(Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence)), None));

        let dir_a = real(&project_a).unwrap();
        let project_a_id = resolve_location(
            &LexicalWorkspaces,
            &DirectoryRequest { owner: ServerOwner::Managed, endpoint: None, raw: dir_a.as_str().to_owned() },
            IdentityOptions::default(),
        )
        .unwrap()
        .project_id()
        .unwrap();
        let real_sub = real(&outside_sub).unwrap();
        let real_root = real(&outside_root).unwrap();
        // Exact read-outside request shape (`file-access.ts:325-334`): card names `sub/*`, `save` widens to `outside_root/*`.
        let read_facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::read").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Tool,
            normalized_resources: vec![format!("{}/*", real_sub.as_str())],
            binding_evidence_digest: None,
            workspace_directory: Some(dir_a),
            target_identity: None,
        };
        let basis = RememberBasis {
            action: String::from("external_directory"),
            save: vec![format!("{}/*", real_root.as_str())],
            policy: None,
            directory_write: false,
        };
        let Some(RememberPlan::CapabilityRules(rules)) =
            remember_plan(&read_facts, Some(&basis), SavedAt::parse("2026-12-25").unwrap())
        else {
            panic!("read-outside with save must be rememberable");
        };
        let parts_a = partitions_of(
            &ApprovalScope::Project { project_id: project_a_id, workspace_key: String::from("wsp_a") },
            None,
            None,
        );
        policy.save_rules(&parts_a, &rules).unwrap();

        // Another project's engine reads `policy.folders_of(&account)`: read-always must contribute zero writable folders.
        assert!(
            policy.folders_of(&AccountPartition::Anonymous).is_empty(),
            "read-outside always-allow must never enter engine writable_roots"
        );

        let supervisor = terminals(layout, policy, projects, account, egress);
        let open = |id: u64, dir: &Path| {
            let lease = ResourceLease {
                lease_id: LeaseId::new(id),
                owner: LeaseOwner::Application,
                generation: LeaseGeneration::new(1),
            };
            let spec = PtySessionSpec {
                program: PathBuf::from("/bin/sh"),
                args: Vec::new(),
                working_dir: dir.to_path_buf(),
                env: vec![(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))],
                size: PtySize { columns: 240, rows: 30 },
            };
            supervisor.open(&lease, &spec).unwrap()
        };
        let writes = |session, file: &Path| {
            let line =
                format!("(echo x >>'{}') 2>/dev/null && echo wrote=$((0+1)). || echo kept=$((0+1)).", file.display());
            ask(&supervisor, session, &line, "=1.").contains("wrote=1.")
        };

        let term_a = open(1, &project_a);
        let term_b = open(2, &project_b);
        let a_writes_sub = writes(term_a, &outside_sub.join("leak-sub"));
        let a_writes_root = writes(term_a, &outside_root.join("leak-root"));
        let b_writes_sub = writes(term_b, &outside_sub.join("leak-b"));
        assert_eq!(supervisor.shutdown(Instant::now() + LONG), 0);

        assert!(!a_writes_sub, "project A terminal must NOT write into a read-only granted folder");
        assert!(!a_writes_root, "project A terminal must NOT write into the wider save root either");
        assert!(!b_writes_sub, "project B terminal must NOT write into project A's read-only granted folder");
    }
}
