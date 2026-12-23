//! The production adapters that need nothing but this machine and the data root: preview
//! authorisation of workspace files, the directory-write identity re-check with its fence truth and
//! folder rules, the capability rules every remembered approval is saved in, the files a running
//! engine reads its memories from, and the port shims the workspace and memory domains are assembled
//! over.
//!
//! None of them decides a product rule: the preview domain decides what may open, the permissions
//! domain what a decision releases. These only resolve real paths, stat them and write the V1
//! documents the engine's fence and policy read.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{
    AccountId, ApprovalScope, CanonicalDirectory, PreviewResourceRef, ProjectId, ServerOwner, WorkspaceId,
};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{
    EpochFence, MutationFailure, ResourceLease, RevisionToken, Sha256Digest, UtcTimestamp,
};
use codepuppy_contracts::settings::MemorySettings;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_engine::PermissionRules;
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_permissions::directory_fence::{
    DirectoryApprovalPorts, DirectoryStat, DirectoryStatFailure, DirectoryTargetIdentity, FenceGrantFailure,
};
use codepuppy_permissions::fingerprint::ApprovalFacts;
use codepuppy_permissions::protected::ProtectedRoots;
use codepuppy_permissions::rules::{
    AccountPartition, CapabilityRule, CapabilityRulesDocument, ExecutionContext, GovernanceMaterialized, LayerView,
    PolicyInputs, PolicyPartition, PolicySelector, PolicyVerdict, RuleEffect, TierMode, WorkspacePartition, evaluate,
};
use codepuppy_platform::{
    FencePolicySpec, FenceTarget, ManagedChild, PlatformPreviewReader, ProcessSpec, PtyError, PtySessionHandle,
    PtySupervisor, xdg_environment,
};
use codepuppy_preview::{AuthorisedResource, ContentFacts, ExpectedIntegrity, ReadPlan, ResolvedLocation};
use codepuppy_settings::SettingsService;
use codepuppy_storage::{PolicyDocument, PolicyJsonStores, read_raw, relative_path, write_durable};
use codepuppy_workspace::{
    DirectoryRequest, DomainError as WorkspaceError, IdentityOptions, MEMORY_CONTEXT_DEFAULT_ITEMS, MEMORY_CONTEXT_DIR,
    MEMORY_CONTEXT_LIMIT_FILE, MemoryCommitError, MemoryContextKey, MemoryPorts, MemoryScope, MemoryService,
    WorkspaceFsPorts, WorkspaceService, memory_context_limit, resolve_location,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{PlatformWriteHardening, SettingsPortsBox};
use crate::application::approval_desk::EngineRequest;

/// The directory of every open workspace, as the host attached it. The preview adapter reads it on
/// whatever thread the preview domain asks from.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceRoots(Arc<Mutex<BTreeMap<WorkspaceId, CanonicalDirectory>>>);

impl WorkspaceRoots {
    /// Replaces the open workspaces with `open`.
    pub fn replace(&self, open: impl IntoIterator<Item = (WorkspaceId, CanonicalDirectory)>) {
        let mut roots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *roots = open.into_iter().collect();
    }

    pub fn directory(&self, workspace: &WorkspaceId) -> Option<CanonicalDirectory> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(workspace).cloned()
    }

    /// Whether `directory` is the directory of an open workspace.
    pub fn is_open(&self, directory: &CanonicalDirectory) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).values().any(|open| open == directory)
    }
}

/// A relative path that stays below its root: no root, no `..`, no `.` segment.
fn stays_below(relative: &str) -> bool {
    let path = Path::new(relative);
    !relative.is_empty() && path.components().all(|component| matches!(component, Component::Normal(_)))
}

/// Authorises workspace files strictly contained in the real directory of their open workspace.
/// A symlink leading out of the workspace, a directory, or a file of a workspace that is not open
/// is refused. Cloud run artifacts, rich blocks and MCP views are the cloud and engine adapters'
/// to authorise; without them they are refused.
#[derive(Clone, Debug, Default)]
pub struct LocalPreviewAuthority {
    roots: WorkspaceRoots,
}

impl LocalPreviewAuthority {
    pub const fn new(roots: WorkspaceRoots) -> Self {
        Self { roots }
    }

    fn workspace_file(
        &self,
        workspace: &WorkspaceId,
        relative: &str,
        fence: &EpochFence,
    ) -> Result<AuthorisedResource, codepuppy_preview::DomainError> {
        let refused = codepuppy_preview::DomainError::NotAuthorised;
        let root = self.roots.directory(workspace).ok_or(refused.clone())?;
        if !stays_below(relative) {
            return Err(refused);
        }
        let contained = codepuppy_platform::contained_file(Path::new(root.as_str()), Path::new(relative))
            .map_err(|_| refused.clone())?;
        let (real_root, real) = (contained.root, contained.file);
        let root = CanonicalDirectory::new(real_root.to_string_lossy().into_owned()).map_err(|_| refused.clone())?;
        let real_path = real.to_string_lossy().into_owned();
        let name = real.file_name().map_or_else(|| relative.to_owned(), |name| name.to_string_lossy().into_owned());
        Ok(AuthorisedResource {
            fence: fence.clone(),
            location: Some(ResolvedLocation { root, real_path }),
            // A workspace file has no recorded digest: its bytes are shown as unverified.
            plan: ReadPlan::Bytes {
                facts: ContentFacts { name, ..ContentFacts::default() },
                integrity: ExpectedIntegrity {
                    total_bytes: Some(contained.bytes),
                    final_digest: None,
                    chunk_digests: Vec::new(),
                },
            },
        })
    }
}

impl codepuppy_preview::Ports for LocalPreviewAuthority {
    fn authorise(
        &self,
        resource: &PreviewResourceRef,
        fence: &EpochFence,
    ) -> Result<AuthorisedResource, codepuppy_preview::DomainError> {
        match resource {
            PreviewResourceRef::WorkspaceFile { workspace_id, relative_path } => {
                self.workspace_file(workspace_id, relative_path, fence)
            }
            _ => Err(codepuppy_preview::DomainError::NotAuthorised),
        }
    }
}

/// The largest workspace file a preview of this host reads.
pub const MAX_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;

/// The reader of the workspace files [`LocalPreviewAuthority`] authorises.
pub fn workspace_file_reader() -> PlatformPreviewReader {
    PlatformPreviewReader::default().with_ceiling(MAX_PREVIEW_BYTES)
}

/// Whose rules those of the signed-in `account` are: the name the host saves them under, and the one an
/// engine is told as it starts and looks them up by. The id itself is personal and stays with the host.
pub fn policy_account(account: &AccountId) -> Option<AccountPartition> {
    let name = format!("acct:{}", Sha256Digest::hash_bytes(account.as_str().as_bytes()).to_hex());
    // A name of this form is always an id. If it were not, nothing is saved as if nobody was signed in.
    AccountId::new(name).ok().map(|account_id| AccountPartition::Account { account_id })
}

/// The policy partition a persistent approval scope is saved in, under `account`.
pub fn partition_of(scope: &ApprovalScope, account: Option<&AccountId>) -> Option<PolicyPartition> {
    let workspace = match scope {
        ApprovalScope::Project { project_id, .. } => WorkspacePartition::Project { project_id: project_id.clone() },
        ApprovalScope::User => WorkspacePartition::UserGlobal,
        ApprovalScope::Once | ApprovalScope::Session => return None,
    };
    let account = match account {
        Some(account) => policy_account(account)?,
        None => AccountPartition::Anonymous,
    };
    Some(PolicyPartition { account, workspace })
}

/// Every partition a persistent approval of a call in `directory` is kept in under `account`: the one
/// under this host's own name of the project and the one the extension of the engine looks it up in,
/// which goes by the engine's name (`policyWorkspace` of `packages/ext/src/policy/index.ts`). It may ask
/// git, so never from a frame.
pub fn partitions_of(
    scope: &ApprovalScope,
    account: Option<&AccountId>,
    directory: Option<&CanonicalDirectory>,
) -> Vec<PolicyPartition> {
    let Some(own) = partition_of(scope, account) else { return Vec::new() };
    let known = directory.filter(|_| matches!(scope, ApprovalScope::Project { .. })).and_then(engine_project);
    let engines = known.map(|project_id| PolicyPartition {
        account: own.account.clone(),
        workspace: WorkspacePartition::Project { project_id },
    });
    [own].into_iter().chain(engines).collect()
}

/// The id the engine gives the project of `directory` (`Project.resolve` of `packages/core/src/project.ts`):
/// the origin of its repository, the id the repository keeps, its first commit, or the folder itself
/// outside a repository. `None` where the engine has no project of its own for it, whose rules it keeps
/// with those of every other place: what is allowed in one project is not saved there.
fn engine_project(directory: &CanonicalDirectory) -> Option<ProjectId> {
    let real = real_path(directory.as_str()).unwrap_or_else(|| directory.as_str().to_owned());
    let store = |folder: &Path| [".git", ".hg"].map(|name| folder.join(name)).into_iter().find(|store| store.exists());
    let id = match Path::new(&real).ancestors().find_map(store) {
        None => sha1_hex(&format!("directory:{real}")),
        Some(store) if store.ends_with(".hg") => kept_project(&store)?,
        Some(store) => {
            let git = |arguments: &[&str]| git_answers(store.parent()?, arguments);
            let origin = git(&["remote", "get-url", "origin"]).and_then(|url| remote_name(&url));
            let origin = origin.map(|name| sha1_hex(&format!("git-remote:{name}")));
            let kept = || kept_project(&store.parent()?.join(git(&["rev-parse", "--git-common-dir"])?.trim()));
            let first = || git(&["rev-list", "--max-parents=0", "HEAD"])?.lines().min().map(str::to_owned);
            origin.or_else(kept).or_else(first)?
        }
    };
    ProjectId::new(id).ok()
}

/// The id a repository keeps in its own folder.
fn kept_project(store: &Path) -> Option<String> {
    let Ok(RawReadOutcome::Bytes(bytes)) = read_raw(&store.join("opencode")) else { return None };
    let kept = String::from_utf8(bytes).ok()?.trim().to_owned();
    (!kept.is_empty()).then_some(kept)
}

/// `host/path` of the remote `url`, the same however it is reached; `None` for one on this computer.
fn remote_name(url: &str) -> Option<String> {
    let (head, rest) = url.trim().split_once(':')?;
    let of_a_scheme = |character: char| character.is_ascii_alphanumeric() || "+-.".contains(character);
    let (host, path) = if head.starts_with(|first: char| first.is_ascii_alphabetic()) && head.chars().all(of_a_scheme) {
        let address = rest.strip_prefix("//").filter(|_| !head.eq_ignore_ascii_case("file"))?;
        let (authority, path) = address.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        let port = host.rfind(':').filter(|at| !host[*at..].contains(']'));
        (port.map_or(host, |at| &host[..at]), path.split(['?', '#']).next()?)
    } else {
        // `user@host:path`, as ssh is told it.
        (head.split_once('@').map_or(head, |(_, host)| host), rest)
    };
    let path = path.trim_start_matches('/');
    let path = path.strip_suffix(".git").or_else(|| path.strip_suffix(".git/")).unwrap_or(path).trim_end_matches('/');
    (!host.is_empty() && !host.contains('/') && !path.is_empty()).then(|| format!("{}/{path}", host.to_lowercase()))
}

/// How long git may take to say something about a repository.
const GIT_ANSWER: Duration = Duration::from_secs(5);

/// What git says in `folder`; `None` when it refuses, is missing or does not answer in time.
fn git_answers(folder: &Path, arguments: &[&str]) -> Option<String> {
    const PASSED: [&str; 12] = [
        "HOME",
        "PATH",
        "USER",
        "TMPDIR",
        "XDG_CONFIG_HOME",
        "SYSTEMROOT",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
    ];
    let quiet = ProcessSpec::new("git", folder).inherit_env(&PASSED).env("GIT_OPTIONAL_LOCKS", "0");
    let spec = arguments.iter().fold(quiet.env("LC_ALL", "C"), |spec, argument| spec.arg(*argument));
    let mut child = ManagedChild::spawn(&spec).ok()?;
    drop(child.take_stdin());
    // Each of the answers asked for fits the pipe.
    let mut answer = child.take_stdout()?;
    let deadline = Instant::now() + GIT_ANSWER;
    let status = loop {
        match child.try_status().ok()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                child.stop(Duration::ZERO);
                return None;
            }
            None => thread::sleep(Duration::from_millis(2)),
        }
    };
    let mut said = String::new();
    answer.read_to_string(&mut said).ok()?;
    status.success().then_some(said)
}

/// SHA-1 of `text` in hex, which is what the engine names projects by. It protects nothing here.
fn sha1_hex(text: &str) -> String {
    let mut message = text.as_bytes().to_vec();
    let bits = (message.len() as u64) * 8;
    message.push(0x80);
    // The length ends the last block.
    message.resize((message.len() + 8).next_multiple_of(64) - 8, 0);
    message.extend(bits.to_be_bytes());
    let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    for block in message.as_chunks::<64>().0 {
        let mut words: Vec<u32> = block.as_chunks::<4>().0.iter().map(|word| u32::from_be_bytes(*word)).collect();
        for at in 16..80 {
            words.push((words[at - 3] ^ words[at - 8] ^ words[at - 14] ^ words[at - 16]).rotate_left(1));
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (at, word) in words.iter().enumerate() {
            let (mixed, constant) = match at / 20 {
                0 => ((b & c) | (!b & d), 0x5a82_7999),
                1 => (b ^ c ^ d, 0x6ed9_eba1),
                2 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6_u32),
            };
            let next = a.rotate_left(5).wrapping_add(mixed).wrapping_add(e).wrapping_add(constant).wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (kept, added) in state.iter_mut().zip([a, b, c, d, e]) {
            *kept = kept.wrapping_add(added);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

/// Whether the user allowed the call `facts` state for good in `partition`. A document this build
/// cannot read allows nothing: the user is asked.
pub fn is_remembered(stores: &PolicyJsonStores, partition: &PolicyPartition, facts: &ApprovalFacts) -> bool {
    let Ok(RawReadOutcome::Bytes(bytes)) = stores.read(PolicyDocument::CapabilityRules) else { return false };
    CapabilityRulesDocument::decode(&bytes).is_ok_and(|document| document.remembers(partition, facts))
}

/// Whether the permissions domain lets the call `facts` state run without a card once the user has
/// permissions approved automatically, under what is saved now for its `project` and for the `user` and
/// under the rules of the user's own configuration, which are written for what the engine `asked`.
/// A refusal, an ask rule and a document this build cannot read leave the call to the user.
pub fn passes_unasked(
    stores: &PolicyJsonStores,
    project: Option<&PolicyPartition>,
    user: Option<&PolicyPartition>,
    facts: &ApprovalFacts,
    asked: &EngineRequest,
) -> bool {
    let document = match stores.read(PolicyDocument::CapabilityRules) {
        Ok(RawReadOutcome::Missing) => Some(CapabilityRulesDocument::default()),
        Ok(RawReadOutcome::Bytes(bytes)) => CapabilityRulesDocument::decode(&bytes).ok(),
        Err(_) => None,
    };
    let mut own = own_rules(stores);
    let governance = governance(stores, own.as_mut());
    let resources: Vec<_> = asked.resources.iter().map(String::as_str).collect();
    let held_back = own.as_ref().map(|own| {
        let effect = own.hold_back(&asked.action, &resources).or(asked.by_rule.then_some(RuleEffect::Ask));
        let selector = PolicySelector::Tool(facts.canonical_tool_id.clone());
        effect.map(|effect| CapabilityRule { selector, effect, binding_evidence_digest: None })
    });
    // They hold in every project, so what is saved for one does not lift them.
    let rules_of = |partition: Option<&PolicyPartition>| {
        let saved = partition.zip(document.as_ref()).map(|(partition, document)| document.rules_for(partition));
        saved.into_iter().flatten().chain(held_back.clone().flatten()).collect::<Vec<_>>()
    };
    let (project, user) = (rules_of(project), rules_of(user));
    let known = document.is_some() && held_back.is_some();
    let layer = |rules| if known { LayerView::Rules(rules) } else { LayerView::Quarantined };
    let inputs = PolicyInputs {
        governance: &governance,
        session: &[],
        project: layer(&project),
        user: layer(&user),
        tier: TierMode::AutoApprove,
        context: ExecutionContext::Interactive,
    };
    matches!(evaluate(facts, &inputs).verdict, PolicyVerdict::Allow(_))
}

/// The permission rules the user wrote in their `config.jsonc`; `None` when it is there and cannot be
/// read, so nobody knows what they want to be asked about.
fn own_rules(stores: &PolicyJsonStores) -> Option<PermissionRules> {
    // The documents of one data root lie where its layout has them.
    let governance = stores.path(PolicyDocument::GovernanceMaterialized);
    let depth = Path::new(relative_path(LayoutKey::GovernanceMaterialized)).components().count();
    let config = governance.ancestors().nth(depth)?.join(relative_path(LayoutKey::Config));
    match read_raw(&config) {
        Ok(RawReadOutcome::Missing) => Some(PermissionRules::default()),
        Ok(RawReadOutcome::Bytes(bytes)) => PermissionRules::of_config(&bytes).ok(),
        Err(_) => None,
    }
}

/// The managed layer of this data root. The document that exists today only hides, disables and
/// rewrites built-in agents, skills and commands, which the engine itself carries out
/// (`projectBuiltinPolicy` in `packages/ui-mac/src/main/codepuppy-builtin-policy.ts`): it sets no
/// ceiling for approvals, and the permission rules it gives an agent join those of the user in `rules`.
/// One that says anything else, or says it in another form, is not understood, so it refuses.
fn governance(stores: &PolicyJsonStores, rules: Option<&mut PermissionRules>) -> GovernanceMaterialized {
    let bytes = match stores.read(PolicyDocument::GovernanceMaterialized) {
        Ok(RawReadOutcome::Missing) => return GovernanceMaterialized::Unmanaged,
        Ok(RawReadOutcome::Bytes(bytes)) => bytes,
        Err(_) => return GovernanceMaterialized::Unreadable,
    };
    let mut unused = PermissionRules::default();
    let rules = rules.unwrap_or(&mut unused);
    let understood = serde_json::from_slice::<Value>(&bytes).is_ok_and(|document| is_builtin_policy(&document))
        && rules.add_governed_agents(&bytes).is_ok();
    if understood { GovernanceMaterialized::Unmanaged } else { GovernanceMaterialized::Unreadable }
}

/// A member a document may have, and whether a value is of its form.
type Member = (&'static str, fn(&Value) -> bool);

/// Whether `value` is an object with no other members than `known`, each of its form.
fn has_only(value: &Value, known: &[Member]) -> bool {
    value.as_object().is_some_and(|record| {
        record.iter().all(|(key, value)| known.iter().any(|(name, valid)| name == key && valid(value)))
    })
}

/// Whether `value` is an object whose every member has this form.
fn each(value: &Value, valid: fn(&Value) -> bool) -> bool {
    value.as_object().is_some_and(|record| record.values().all(valid))
}

/// Whether `value` is the document [`governance`] knows, member for member as `materializeEdits` writes it.
fn is_builtin_policy(value: &Value) -> bool {
    const REQUIRED: [&str; 2] = ["keys", "document"];
    fn path(value: &Value) -> bool {
        value.as_array().is_some_and(|path| path.iter().all(Value::is_string))
    }
    fn on(value: &Value) -> bool {
        value == &Value::Bool(true)
    }
    fn positive(value: &Value) -> bool {
        value.as_u64().is_some_and(|number| number > 0)
    }
    fn verdict(value: &Value) -> bool {
        value == "allow" || value == "deny"
    }
    fn agent(value: &Value) -> bool {
        let fields: [Member; 10] = [
            ("hidden", on),
            ("disable", on),
            ("prompt", Value::is_string),
            ("model", Value::is_string),
            ("description", Value::is_string),
            ("variant", Value::is_string),
            ("color", Value::is_string),
            ("temperature", Value::is_number),
            ("steps", positive),
            ("permission", Value::is_object),
        ];
        has_only(value, &fields)
    }
    fn command(value: &Value) -> bool {
        value.get("template").is_some()
            && has_only(value, &[("template", Value::is_string), ("description", Value::is_string)])
    }
    fn permission(value: &Value) -> bool {
        has_only(value, &[("skill", |skills| each(skills, verdict))])
    }
    fn document(value: &Value) -> bool {
        let agents: fn(&Value) -> bool = |agents| each(agents, agent);
        has_only(value, &[("agent", agents), ("command", |all| each(all, command)), ("permission", permission)])
    }
    REQUIRED.iter().all(|name| value.get(name).is_some())
        && has_only(
            value,
            &[("keys", |keys| keys.as_array().is_some_and(|keys| keys.iter().all(path))), ("document", document)],
        )
}

/// [`persist_rules_in`] one partition.
pub fn persist_rules(
    stores: &PolicyJsonStores,
    partition: &PolicyPartition,
    rules: Vec<CapabilityRule>,
) -> Result<(), MutationFailure<StorageFailure>> {
    persist_rules_in(stores, std::slice::from_ref(partition), rules)
}

/// Saves `rules` in each of `partitions` of the V1 capability rules document at once, in the bytes V1
/// writes. A document this build cannot read is never overwritten; a rule the document cannot state is
/// refused before anything is written.
pub fn persist_rules_in(
    stores: &PolicyJsonStores,
    partitions: &[PolicyPartition],
    rules: Vec<CapabilityRule>,
) -> Result<(), MutationFailure<StorageFailure>> {
    let refused = || MutationFailure::definite(StorageFailure::Other);
    let mut document = match stores.read(PolicyDocument::CapabilityRules).map_err(MutationFailure::definite)? {
        RawReadOutcome::Missing => CapabilityRulesDocument::default(),
        RawReadOutcome::Bytes(bytes) => CapabilityRulesDocument::decode(&bytes).map_err(|_| refused())?,
    };
    for rule in rules {
        for partition in partitions {
            document.upsert(partition, rule.clone()).map_err(|_| refused())?;
        }
    }
    let bytes = document.encode().map_err(|_| refused())?;
    stores.commit(PolicyDocument::CapabilityRules, &bytes)
}

/// One writable location of the fence truth (`WritableLocationTruth` in
/// `process-fence-workspaces.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WritableLocation {
    source_path: String,
    target_path: String,
    kind: LocationKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LocationKind {
    Directory,
    File,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WritableLocations {
    v: u32,
    entries: Vec<WritableLocation>,
}

const WRITE_LOCATIONS_VERSION: u32 = 1;

/// Adds `directory` to the fence's writable locations (`state/fence/write-locations.json`), which
/// only the desktop writes and the engine's fence planner reads at its next revision. A truth this
/// build cannot read is never overwritten.
fn add_write_location(
    stores: &PolicyJsonStores,
    directory: &CanonicalDirectory,
) -> Result<(), MutationFailure<FenceGrantFailure>> {
    let refused = || MutationFailure::definite(FenceGrantFailure::Refused);
    let mut truth = match stores.read(PolicyDocument::WriteLocations).map_err(|_| refused())? {
        RawReadOutcome::Missing => WritableLocations { v: WRITE_LOCATIONS_VERSION, entries: Vec::new() },
        RawReadOutcome::Bytes(bytes) => match serde_json::from_slice::<WritableLocations>(&bytes) {
            Ok(truth) if truth.v == WRITE_LOCATIONS_VERSION => truth,
            _ => return Err(refused()),
        },
    };
    let path = directory.as_str().to_owned();
    let known = truth.entries.iter().any(|entry| entry.source_path == path && entry.kind == LocationKind::Directory);
    if known {
        return Ok(());
    }
    truth.entries.push(WritableLocation {
        source_path: path.clone(),
        target_path: path,
        kind: LocationKind::Directory,
    });
    let mut bytes = serde_json::to_vec_pretty(&truth).map_err(|_| refused())?;
    bytes.push(b'\n');
    stores.commit(PolicyDocument::WriteLocations, &bytes).map_err(|failure| match failure {
        MutationFailure::Definite { .. } => refused(),
        MutationFailure::Ambiguous { correlation_id, cause } => MutationFailure::Ambiguous { correlation_id, cause },
    })
}

/// The system's temporary folders, which the engine, a shell and the tools they run write (rows W11
/// and W12 of `packages/ui-mac/src/main/process-fence-profile.ts`).
const TEMPORARY_ROOTS: [&str; 2] = ["/private/tmp", "/private/var/folders"];

/// `protected` with what the home of the user who runs this process keeps. It looks at the disk, so
/// never from a frame.
pub fn protected_for_user(protected: ProtectedRoots) -> ProtectedRoots {
    let home = xdg_environment().ok().map(|user| user.home);
    protected_for(protected, home.as_deref())
}

/// `protected` with what `home` keeps, each location also under the path it really has: a fence knows
/// no other, and a folder of settings is often a link into a repository.
fn protected_for(protected: ProtectedRoots, home: Option<&Path>) -> ProtectedRoots {
    let home = home.and_then(|home| Some(stat_directory(home.to_str()?).ok()?.canonical_dir));
    let listed = home.iter().fold(protected, ProtectedRoots::with_home);
    listed.followed(real_path)
}

/// The path `path` leads to: every link of what exists is followed, the rest keeps its names.
fn real_path(path: &str) -> Option<String> {
    let path = Path::new(path);
    let (known, real) = path.ancestors().find_map(|known| Some((known, std::fs::canonicalize(known).ok()?)))?;
    let rest = path.strip_prefix(known).ok()?;
    let real = if rest.as_os_str().is_empty() { real } else { real.join(rest) };
    real.to_str().map(str::to_owned)
}

/// The fence everything that works for the user in this data root starts from: it writes `scratch`,
/// the temporary folders and what the user granted. The data root, whose real folder is
/// `data_root`, stays read-only, what is protected stays closed in every folder that is granted and
/// the credential files are out of reach (ADR-051#sandbox). There is no way to the network in it yet.
pub(super) fn data_root_fence(
    layout: &ResolvedDataLayout,
    policy: &PolicyJsonStores,
    data_root: CanonicalDirectory,
    scratch: CanonicalDirectory,
) -> Option<FencePolicySpec> {
    let home = xdg_environment().ok().map(|user| user.home);
    data_root_fence_of(layout, policy, data_root, scratch, home.as_deref(), None)
}

/// [`data_root_fence`] for the user whose home is `home`, around an engine that keeps its data in
/// `engine_data`.
pub(super) fn data_root_fence_of(
    layout: &ResolvedDataLayout,
    policy: &PolicyJsonStores,
    data_root: CanonicalDirectory,
    scratch: CanonicalDirectory,
    home: Option<&Path>,
    engine_data: Option<&CanonicalDirectory>,
) -> Option<FencePolicySpec> {
    // A data root that is spelled another way still is this one.
    let spelled = CanonicalDirectory::new(layout.root().to_str()?).ok();
    let roots = [Some(data_root.clone()), spelled.filter(|spelled| *spelled != data_root)];
    let listed = ProtectedRoots::new(roots.into_iter().flatten().collect());
    let listed = protected_for(engine_data.into_iter().fold(listed, ProtectedRoots::with_engine_data), home);
    let temporary = TEMPORARY_ROOTS.into_iter().map(CanonicalDirectory::new);
    let mut writable_roots = temporary.collect::<Result<Vec<_>, _>>().ok()?;
    writable_roots.extend(granted_write_locations(policy, &listed));
    Some(FencePolicySpec {
        writable_roots,
        engine_storage: Vec::new(),
        scratch,
        protected: listed.configuration().iter().map(FenceTarget::from).collect(),
        desktop_data_root: Some(data_root),
        credential_stores: listed.credentials().iter().map(FenceTarget::from).collect(),
        loopback_egress_proxy_port: None,
        unix_sockets: Vec::new(),
    })
}

/// The directories the fence truth lets the engine write, each only while its path still is the real
/// directory it named and is not `protected` itself. A truth that cannot be read grants nothing.
fn granted_write_locations(stores: &PolicyJsonStores, protected: &ProtectedRoots) -> Vec<CanonicalDirectory> {
    let Ok(RawReadOutcome::Bytes(bytes)) = stores.read(PolicyDocument::WriteLocations) else { return Vec::new() };
    let truth = serde_json::from_slice::<WritableLocations>(&bytes).ok();
    let entries = truth.filter(|truth| truth.v == WRITE_LOCATIONS_VERSION).map(|truth| truth.entries);
    let directories = entries.into_iter().flatten().filter(|entry| entry.kind == LocationKind::Directory);
    directories
        .filter_map(|entry| {
            let found = stat_directory(&entry.target_path).ok()?.canonical_dir;
            (found.as_str() == entry.target_path && !protected.closes(&found)).then_some(found)
        })
        .collect()
}

/// What a stat of `path` found now, as the permissions domain compares it.
pub fn stat_directory(path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
    match codepuppy_platform::directory_identity(Path::new(path)) {
        Ok(identity) => {
            let canonical_dir = CanonicalDirectory::new(identity.canonical.to_string_lossy().into_owned())
                .map_err(|_| DirectoryStatFailure::Unreadable)?;
            Ok(DirectoryStat { canonical_dir, device_id: identity.device, inode_id: identity.inode })
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(DirectoryStatFailure::Missing),
        Err(_) => Err(DirectoryStatFailure::Unreadable),
    }
}

/// The identity a directory-write card shows: the path the engine asked for, the real directory it
/// resolves to and its `(device, inode)` now. `None` when it cannot be identified.
pub fn identify_directory(requested_path: &str) -> Option<DirectoryTargetIdentity> {
    let stat = stat_directory(requested_path).ok()?;
    Some(DirectoryTargetIdentity {
        requested_path: requested_path.to_owned(),
        canonical_dir: stat.canonical_dir,
        device_id: stat.device_id,
        inode_id: stat.inode_id,
        is_protected_subpath: false,
    })
}

/// The directory-write ports of one decision: the real re-stat, the fence truth and the folder rule
/// saved in the deciding account's partition.
pub struct LocalDirectoryApprovals<'a> {
    pub stores: &'a PolicyJsonStores,
    pub account: Option<AccountId>,
}

impl DirectoryApprovalPorts for LocalDirectoryApprovals<'_> {
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        stat_directory(requested_path)
    }

    fn grant_fence_directory(
        &self,
        directory: &CanonicalDirectory,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        add_write_location(self.stores, directory)
    }

    fn persist_folder_rule(
        &self,
        scope: &ApprovalScope,
        rule: &CapabilityRule,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let partition =
            partition_of(scope, self.account.as_ref()).ok_or(MutationFailure::definite(StorageFailure::Other))?;
        persist_rules(self.stores, &partition, vec![rule.clone()])
    }
}

/// [`LocalDirectoryApprovals`] for a request that came from the folder `project`: the folder rule is kept
/// where the extension of the engine looks for it too.
pub struct ProjectDirectoryApprovals<'a> {
    pub local: LocalDirectoryApprovals<'a>,
    pub project: Option<CanonicalDirectory>,
}

impl DirectoryApprovalPorts for ProjectDirectoryApprovals<'_> {
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        self.local.restat(requested_path)
    }

    fn grant_fence_directory(
        &self,
        directory: &CanonicalDirectory,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        self.local.grant_fence_directory(directory, fence)
    }

    fn persist_folder_rule(
        &self,
        scope: &ApprovalScope,
        rule: &CapabilityRule,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let partitions = partitions_of(scope, self.local.account.as_ref(), self.project.as_ref());
        if partitions.is_empty() {
            return Err(MutationFailure::definite(StorageFailure::Other));
        }
        persist_rules_in(self.local.stores, &partitions, vec![rule.clone()])
    }
}

// ── workspace and memory assembly ─────────────────────────────────────────────────────

/// Memory storage behind one trait object, so the service is the same type whichever store the
/// composition root chose.
pub struct MemoryPortsBox(pub Box<dyn MemoryPorts>);

impl MemoryPorts for MemoryPortsBox {
    fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
        self.0.read_memory(scope)
    }

    fn commit_memory(
        &self,
        scope: &MemoryScope,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        self.0.commit_memory(scope, expected, bytes)
    }
}

/// Workspace identity from the spelling alone: a directory names a workspace only when it is already
/// a canonical absolute path. Nothing is read from the disk, so a link spelled differently opens its
/// own workspace. Tests and replays without real directories use it.
#[derive(Clone, Copy, Debug, Default)]
pub struct LexicalWorkspaces;

impl WorkspaceFsPorts for LexicalWorkspaces {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        CanonicalDirectory::new(raw).map_err(|_| StorageFailure::NotAFile)
    }
}

/// How long what runs in a terminal has to end by itself once the terminal closed.
const TERMINAL_GRACE: Duration = Duration::from_secs(2);

/// What the workspace registry of a host asks outside itself: how a directory is named, and the end
/// of the terminal session under a lease that was released.
#[derive(Clone)]
pub struct HostWorkspaces {
    pub folders: Arc<dyn WorkspaceFsPorts>,
    /// `None` while no terminal can run: a lease then holds nothing outside the registry.
    pub pty: Option<Arc<dyn PtySupervisor>>,
}

impl WorkspaceFsPorts for HostWorkspaces {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        self.folders.resolve_realpath(raw)
    }
}

impl codepuppy_workspace::Ports for HostWorkspaces {
    /// Never waits for the session to end. One that could not be released stays the supervisor's,
    /// which ends it with the application.
    fn release_lease(&self, lease: &ResourceLease) -> Result<(), WorkspaceError> {
        let Some(pty) = &self.pty else { return Ok(()) };
        match pty.release(PtySessionHandle::from(lease), TERMINAL_GRACE) {
            // Nothing ever ran under the lease, or its session is gone already.
            Ok(()) | Err(PtyError::UnknownSession) => Ok(()),
            Err(PtyError::Spawn(_) | PtyError::Io(_)) => Err(WorkspaceError::ReleaseFailed),
        }
    }
}

/// The workspace registry of one desktop host.
pub type DesktopWorkspaces = WorkspaceService<HostWorkspaces>;

/// The registration source the models domain reads, shared so the domain can be rebuilt over it.
pub struct SharedRegistration(pub Arc<dyn RegistrationSource>);

impl RegistrationSource for SharedRegistration {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.0.snapshot()
    }
}

/// The host clock handed to services that take a clock by value.
#[derive(Clone)]
pub struct SharedClock(pub Arc<dyn ClockPort>);

impl ClockPort for SharedClock {
    fn now_utc(&self) -> UtcTimestamp {
        self.0.now_utc()
    }

    fn monotonic(&self) -> MonotonicInstant {
        self.0.monotonic()
    }
}

/// The memory domain of one desktop host.
pub type DesktopMemory = MemoryService<MemoryPortsBox, SharedClock>;

/// What decides which memories are carried besides the memory itself.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CarriedUnder {
    settings: MemorySettings,
    open: Vec<(ProjectId, CanonicalDirectory)>,
}

/// Stored memories, each at the revision it had when it was read; one that could not be read has none.
type ReadMemories = Vec<(MemoryScope, Option<RevisionToken>)>;

/// The files a running engine reads its memories from before every model call: what is written here
/// holds from its next one, without a restart (engine:ADR-045#injection). They are only ever a copy
/// of what the memory domain stores, as far as the user's settings let it into a conversation.
pub struct MemoryContext {
    folder: PathBuf,
    settings: Arc<SettingsService<SettingsPortsBox>>,
    memory: Arc<DesktopMemory>,
    workspaces: Arc<DesktopWorkspaces>,
    /// What the files were last asked to follow. Held only to compare, never while the disk is used.
    followed: Mutex<Option<CarriedUnder>>,
    /// The stored memories the files were made of. `None` while the files may not say what is stored.
    /// Held only to look or to replace.
    made_of: Mutex<Option<ReadMemories>>,
    /// Held for a whole refresh: the last one to run reads everything after every earlier one.
    writing: Mutex<()>,
}

impl MemoryContext {
    /// The files of the data root `root`. Nothing is read or written until [`Self::refresh`].
    pub fn new(
        root: &Path,
        settings: Arc<SettingsService<SettingsPortsBox>>,
        memory: Arc<DesktopMemory>,
        workspaces: Arc<DesktopWorkspaces>,
    ) -> Self {
        let folder = root.join(MEMORY_CONTEXT_DIR);
        let (followed, made_of, writing) = (Mutex::default(), Mutex::default(), Mutex::default());
        Self { folder, settings, memory, workspaces, followed, made_of, writing }
    }

    /// `None` while the settings cannot be read: what the user wants is not known, so the files stay.
    fn now(&self) -> Option<CarriedUnder> {
        let settings = self.settings.shared_snapshot().ui.as_ref()?.value.memory.clone();
        let open = self.workspaces.snapshot().open;
        Some(CarriedUnder { settings, open: open.into_iter().map(|open| (open.project, open.directory)).collect() })
    }

    /// Whether the settings or the open projects changed since the last refresh or the last time this
    /// was asked: the caller refreshes then. Reads no file.
    pub fn take_due(&self) -> bool {
        let Some(now) = self.now() else { return false };
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        if followed.as_ref() == Some(&now) {
            return false;
        }
        *followed = Some(now);
        true
    }

    /// [`Self::refresh`], unless every memory in the files is stored as it was when they were made of it.
    /// The user edits and removes those in other programs too, where nobody tells of it. Off the frame
    /// only.
    pub fn refresh_if_edited(&self) -> Result<(), MutationFailure<StorageFailure>> {
        let made_of = self.made_of.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let as_it_was = |(scope, at): &(MemoryScope, _)| self.memory.stored_revision(scope).ok() == *at;
        if made_of.is_some_and(|made_of| made_of.iter().all(as_it_was)) { Ok(()) } else { self.refresh() }
    }

    /// Brings the files up to date with the memory and the settings as they are now. A file that says
    /// so already is not written again, and a data root with nothing to carry gets none. One that
    /// cannot be written keeps no other from being brought up to date. Off the frame only.
    pub fn refresh(&self) -> Result<(), MutationFailure<StorageFailure>> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(now) = self.now() else { return Ok(()) };
        *self.followed.lock().unwrap_or_else(PoisonError::into_inner) = Some(now.clone());
        // Until all of it worked the files are not known to say what is stored.
        let made_of = |of| *self.made_of.lock().unwrap_or_else(PoisonError::into_inner) = of;
        made_of(None);
        let mut read = ReadMemories::new();
        let written = self.written_before()?;
        let mut scopes = BTreeMap::from([(MemoryContextKey::user_private(), Some(MemoryScope::UserPrivate))]);
        let open = now.open.into_iter();
        scopes
            .extend(open.map(|(id, folder)| (MemoryContextKey::of_directory(&folder), Some(MemoryScope::Project(id)))));
        for key in written.iter().flatten() {
            scopes.entry(key.clone()).or_insert_with(|| project_of(key));
        }
        let mut carried = |scope: Option<MemoryScope>| {
            let Some(scope) = scope.filter(|_| now.settings.inject) else { return Vec::new() };
            // Looked up first: an edit between the two is taken for one that is still to follow.
            let at = self.memory.stored_revision(&scope).ok();
            // A memory that cannot be read is not carried, as in the domain's own injection.
            let entries = self.memory.read(&scope).map(|memory| memory.confirmed).unwrap_or_default();
            read.push((scope, at));
            entries
        };
        let mut carries = now.settings.max_items != MEMORY_CONTEXT_DEFAULT_ITEMS;
        let mut files = vec![(MEMORY_CONTEXT_LIMIT_FILE.to_owned(), memory_context_limit(&now.settings))];
        for (key, scope) in scopes {
            let entries = carried(scope);
            carries |= !entries.is_empty();
            files.push((key.file_name(), key.render(&entries)));
        }
        if written.is_some() || carries {
            let outcomes: Vec<_> = files.iter().map(|(name, text)| self.write(name, text)).collect();
            outcomes.into_iter().collect::<Result<(), _>>()?;
        }
        made_of(Some(read));
        Ok(())
    }

    /// Whose memories were written here before, by this run or an earlier one: a project that is closed
    /// now may still have a chat that runs. `None` when nothing ever was.
    fn written_before(&self) -> Result<Option<Vec<MemoryContextKey>>, MutationFailure<StorageFailure>> {
        let unlisted = || MutationFailure::definite(StorageFailure::Other);
        let folder = match codepuppy_platform::directory_identity(&self.folder) {
            Ok(folder) => folder.canonical,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(unlisted()),
        };
        let root = CanonicalDirectory::new(folder.to_string_lossy()).map_err(|_| unlisted())?;
        // Every one of them: a file that was passed over would go on telling what it holds.
        let all = BTreeMap::from([(String::new(), usize::MAX)]);
        let listed = codepuppy_platform::filesystem::list_tree_with_limits(&root, &BTreeSet::new(), &all, usize::MAX)
            .map_err(|_| unlisted())?;
        let key = |name: &str| match read_raw(&folder.join(name)) {
            Ok(RawReadOutcome::Bytes(bytes)) => MemoryContextKey::of_file(&String::from_utf8_lossy(&bytes)),
            _ => None,
        };
        Ok(Some(listed.iter().filter_map(|file| key(&file.name)).collect()))
    }

    fn write(&self, name: &str, text: &str) -> Result<(), MutationFailure<StorageFailure>> {
        let path = self.folder.join(name);
        let says_so = || matches!(read_raw(&path), Ok(RawReadOutcome::Bytes(kept)) if kept == text.as_bytes());
        if says_so() {
            return Ok(());
        }
        let written = write_durable(&path, text.as_bytes(), Confidentiality::OwnerOnly, &PlatformWriteHardening);
        // An engine reads what is there, also when nobody could confirm that it survives a power cut.
        if says_so() { Ok(()) } else { written }
    }
}

/// The project whose directory `key` names. `None` when it names none, which then carries nothing.
fn project_of(key: &MemoryContextKey) -> Option<MemoryScope> {
    let request = DirectoryRequest { owner: ServerOwner::Managed, endpoint: None, raw: key.as_str().to_owned() };
    let location = resolve_location(&LexicalWorkspaces, &request, IdentityOptions::default()).ok()?;
    location.project_id().ok().map(MemoryScope::Project)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    /// The permissions domain names the locations of a data root itself. This is where they are.
    #[test]
    fn the_protected_list_names_the_places_the_layout_has_them_in() {
        use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
        use codepuppy_permissions::protected::{ProtectedLocation, TOOL_POLICY_FOLDER};

        let root = DataRoot::new("/data").unwrap();
        let layout = codepuppy_storage::resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root });
        let layout = layout.unwrap();
        let listed = ProtectedRoots::new(vec![CanonicalDirectory::new("/data").unwrap()]);
        let at = |path: &Path| ProtectedLocation::Subtree(path.to_str().unwrap().to_owned());
        let stores = [LayoutKey::Credentials, LayoutKey::ConnectorRuntime, LayoutKey::Crashpad];
        assert_eq!(listed.credentials(), stores.map(|key| at(layout.path(key))));
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let storage = codepuppy_engine::resolve_engine_storage(&layout, &roots, None).unwrap();
        let policy = [&storage.interactive, &storage.automation].map(|own| at(&own.data.join(TOOL_POLICY_FOLDER)));
        assert_eq!(policy[0], policy[1]);
        assert_eq!(listed.configuration(), [at(&storage.interactive.config), policy[0].clone()]);
    }

    #[test]
    fn a_project_is_named_as_the_engine_names_it() {
        assert_eq!(sha1_hex(""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex("abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        for length in [55, 56, 63, 64, 119, 120] {
            assert_eq!(sha1_hex(&"a".repeat(length)).len(), 40, "{length}");
        }
        assert_eq!(sha1_hex(&"a".repeat(64)), "0098ba824b5c16427bd7a1122a5a442a25ec644d");
        assert_eq!(sha1_hex(&"a".repeat(56)), "c2db330f6083854c99d4b5bfb6e8f29f201be699");
        // The forms `Project.resolve` takes for one remote.
        for url in [
            "https://github.com/Owner/repo.git",
            "https://user:token@GitHub.com:443/Owner/repo.git/",
            "ssh://git@github.com:22/Owner/repo",
            "git@github.com:Owner/repo.git",
            " https://github.com/Owner/repo/?x=1 ",
        ] {
            assert_eq!(remote_name(url).as_deref(), Some("github.com/Owner/repo"), "{url}");
        }
        for own in ["file:///srv/repo.git", "/srv/repo.git", "../repo", "https://github.com/", "host:repo", ""] {
            assert_eq!(remote_name(own), None, "{own}");
        }
    }

    /// A rule for a project is kept where the engine looks for it, for the account that is signed in and
    /// no other. What is allowed in a folder the engine has no project for is not allowed everywhere.
    #[test]
    fn a_rule_of_a_project_is_kept_where_the_engine_looks_for_it() {
        use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
        use codepuppy_permissions::rules::{CapabilityGrant, SavedAt};

        let made = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("cp-engine-project-{made}"));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let folder = |name: &str| {
            std::fs::create_dir_all(root.join(name).join("inside")).unwrap();
            CanonicalDirectory::new(root.join(name).join("inside").to_str().unwrap()).unwrap()
        };
        let git = |name: &str, arguments: &[&str]| {
            let user = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            let ran =
                std::process::Command::new("git").current_dir(root.join(name)).args(user).args(arguments).output();
            let ran = ran.unwrap();
            assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
            String::from_utf8(ran.stdout).unwrap().trim().to_owned()
        };
        let named =
            |directory: &CanonicalDirectory| engine_project(directory).map(|project| project.as_str().to_owned());

        let plain = folder("plain");
        assert_eq!(named(&plain), Some(sha1_hex(&format!("directory:{}", plain.as_str()))));
        let repository = folder("repository");
        git("repository", &["init", "--quiet"]);
        assert_eq!(named(&repository), None, "nothing tells this repository from another");
        git("repository", &["commit", "--quiet", "--allow-empty", "-m", "first"]);
        git("repository", &["commit", "--quiet", "--allow-empty", "-m", "second"]);
        let first = git("repository", &["rev-list", "--max-parents=0", "HEAD"]);
        assert_eq!(named(&repository), Some(first));
        std::fs::write(root.join("repository/.git/opencode"), "kept-before\n").unwrap();
        assert_eq!(named(&repository).as_deref(), Some("kept-before"));
        git("repository", &["worktree", "add", "--quiet", "../beside"]);
        assert_eq!(named(&folder("beside")).as_deref(), Some("kept-before"), "a worktree is of its repository");
        // `remoteID("github.com/owner/repo")` of `packages/core/test/project.test.ts`.
        git("repository", &["remote", "add", "origin", "git@github.com:owner/repo.git"]);
        assert_eq!(named(&repository), Some("b00635c341dc9efd562030331b5ef18a77e1ac56".to_owned()));

        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.join("data")).unwrap() };
        let layout = codepuppy_storage::resolve_data_layout(&layout).unwrap();
        let stores = PolicyJsonStores::new(&layout, Arc::new(PlatformWriteHardening));
        let (one, other) = (AccountId::new("one").unwrap(), AccountId::new("other").unwrap());
        let scope =
            ApprovalScope::Project { project_id: ProjectId::new("prj_1").unwrap(), workspace_key: String::new() };
        let (action, resource) = ("shell".to_owned(), "echo one".to_owned());
        let saved_at = SavedAt::parse("2026-12-23").unwrap();
        let grant = CapabilityGrant { action, resource, exact: true, saved_at };
        let selector = PolicySelector::Capability(grant);
        let rule = CapabilityRule { selector, effect: RuleEffect::Allow, binding_evidence_digest: None };
        let approvals = ProjectDirectoryApprovals {
            local: LocalDirectoryApprovals { stores: &stores, account: Some(one.clone()) },
            project: Some(repository.clone()),
        };
        approvals.persist_folder_rule(&scope, &rule).unwrap();
        let bytes = std::fs::read(stores.path(PolicyDocument::CapabilityRules)).unwrap();
        let document = CapabilityRulesDocument::decode(&bytes).unwrap();
        let kept = |account: Option<&AccountId>, project: &str| {
            let project_id = ProjectId::new(project).unwrap();
            let scope = ApprovalScope::Project { project_id, workspace_key: String::new() };
            document.rules_for(&partition_of(&scope, account).unwrap()).len()
        };
        let engines = named(&repository).unwrap();
        assert_eq!([kept(Some(&one), "prj_1"), kept(Some(&one), &engines)], [1, 1]);
        for account in [Some(&other), None] {
            assert_eq!([kept(account, "prj_1"), kept(account, &engines)], [0, 0], "{account:?}");
        }
        for account in [Some(&one), Some(&other), None] {
            let everywhere = partition_of(&ApprovalScope::User, account).unwrap();
            assert!(document.rules_for(&everywhere).is_empty(), "{account:?}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_paths_that_stay_below_their_root_are_relative() {
        assert!(stays_below("src/report.rs"));
        for refused in ["", "../etc/passwd", "/etc/passwd", "src/../../x", "./src"] {
            assert!(!stays_below(refused), "{refused}");
        }
    }
}
