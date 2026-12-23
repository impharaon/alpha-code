//! `PluginPackageV2` admission (writer `package-admission`, T08).
//!
//! What this host requires of a package beside the kernel's grammar, which [`crate::decoder`]
//! judges: a newer grammar is never partially interpreted, every archive path is a canonical
//! relative path inside the package, symlinks cannot leave the package, component identities are
//! unique, executable components declare where their code comes from and every privilege they need,
//! and sensitive options never travel as plain values.
//!
//! It is stricter than the kernel where a valid definition could not be installed as it was
//! digested: paths that collide on a case-insensitive volume or carry a control character, links in
//! a host-code package, a plain default on a sensitive option, and an order of paths it cannot
//! collate. The shared corpus names each (`docs/verification/2026-12-23-t08-shared-package-parity`).
//!
//! The validator is pure: it reads only the request it is given and reports every finding as a
//! typed [`AdmissionDiagnostic`]. Diagnostics are sorted and deduplicated, so the same package
//! yields the same report regardless of the order its archive entries were listed in.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{ComponentKind, ContentDigest, InstallScope, PackageId};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde_json::Number;

use crate::InstalledPackage;
use crate::decoder::KernelErrorCode;
use crate::sha256::sha256;

mod tree_order;

/// Highest package grammar revision this kernel interprets.
pub const KERNEL_REVISION: u32 = 9;
/// Lowest grammar revision that may declare a native host-code executable (kernel revision 5).
pub const NATIVE_HOST_CODE_KERNEL_REVISION: u32 = 5;
/// Most components one package may contribute.
pub const MAX_COMPONENTS: usize = 256;
/// Most symlink expansions while resolving one path; beyond it the link is treated as a cycle.
pub const MAX_SYMLINK_EXPANSIONS: usize = 256;
const MAX_MODE: u32 = 0o7777;
const SKILL_MANIFEST_NAME: &str = "SKILL.md";

// ── manifest model ───────────────────────────────────────────────────────────────────────

/// One node of a package archive as captured: symlinks keep their target text and are never followed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchiveNode {
    Directory { mode: u32 },
    File { mode: u32, bytes: u64, digest: Sha256Digest },
    Symlink { target: String },
}

/// One archive entry at a package-relative path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub path: String,
    pub node: ArchiveNode,
}

/// Install scope without its project identity, as a package declares what it supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScopeKind {
    Global,
    Project,
}

impl ScopeKind {
    pub const fn of(scope: &InstallScope) -> Self {
        match scope {
            InstallScope::Global => Self::Global,
            InstallScope::Project { .. } => Self::Project,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Distribution {
    CodePuppy,
    ThirdParty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SupportTier {
    FirstParty,
    Curated,
    Community,
}

/// Who publishes and supports a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ownership {
    pub publisher: String,
    pub curated: bool,
    pub distributed: Distribution,
    pub support_tier: SupportTier,
}

impl Ownership {
    const fn first_party(&self) -> bool {
        matches!(self.distributed, Distribution::CodePuppy) && matches!(self.support_tier, SupportTier::FirstParty)
    }
}

/// How an executable component's code runs on this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NativeRuntime {
    /// A JavaScript plugin module loaded into the engine host process.
    OpenCodePlugin,
    /// A native executable shipped in the package (first-party only, kernel revision 5).
    HostCode,
}

/// Root a filesystem privilege is anchored to; there is no absolute-path form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FsRoot {
    PackageRoot,
    PluginData,
    Workspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FsAccess {
    Read,
    ReadWrite,
}

/// One privilege an executable component needs. Wildcards are never accepted.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PolicyResource {
    /// A host name or IPv4 address, optionally with `:port`.
    Network { host: String },
    /// `relative` is a canonical package-style relative path below `root`; empty names the root itself.
    Filesystem { root: FsRoot, relative: String, access: FsAccess },
    /// One environment variable by exact name.
    Env { name: String },
}

/// Declaration every engine plugin must carry, and any other executable component may.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCodeDecl {
    pub runtime: NativeRuntime,
    /// Stable identity of where the code comes from; grants are bound to it.
    pub host_code_source_key: Option<String>,
    /// `None` means undeclared and is rejected; `Some(vec![])` explicitly needs no privilege.
    pub policy_resources: Option<Vec<PolicyResource>>,
}

/// One contributed component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentDecl {
    pub id: String,
    pub kind: ComponentKind,
    pub source_path: String,
    pub host_code: Option<HostCodeDecl>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OptionKind {
    Text,
    Number,
    Boolean,
}

/// A non-secret option value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum OptionValue {
    Text(String),
    Number(Number),
    Boolean(bool),
}

impl OptionValue {
    pub const fn kind(&self) -> OptionKind {
        match self {
            Self::Text(_) => OptionKind::Text,
            Self::Number(_) => OptionKind::Number,
            Self::Boolean(_) => OptionKind::Boolean,
        }
    }
}

/// Schema of one user option. A `sensitive` option is bound to a credential, never to a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionSpec {
    pub kind: OptionKind,
    pub required: bool,
    pub sensitive: bool,
    pub default: Option<OptionValue>,
}

/// A copy-materialized `PluginPackageV2` manifest together with its captured archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginPackageV2 {
    pub id: PackageId,
    pub name: String,
    /// Empty when the definition names no version, which the kernel grammar allows.
    pub version: String,
    pub display_name: Option<String>,
    pub ownership: Ownership,
    pub min_kernel_revision: u32,
    pub scopes: Vec<ScopeKind>,
    /// The package's own claim that it runs host code; must agree with its components.
    pub risk_host_code: bool,
    pub components: Vec<ComponentDecl>,
    pub options: BTreeMap<String, OptionSpec>,
    pub content_digest: ContentDigest,
    pub archive: Vec<ArchiveEntry>,
}

/// Opaque reference to a credential held by the credential store.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CredentialBindingRef(String);

impl CredentialBindingRef {
    /// Accepts 1–256 bytes without control characters.
    pub fn new(value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        (!value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)).then_some(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for CredentialBindingRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CredentialBindingRef({:?})", self.0)
    }
}

/// How a sensitive option is satisfied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretBinding {
    /// A credential already in the credential store.
    Credential(CredentialBindingRef),
    /// A value the user just entered; it is stored as a credential and never printed.
    Inline(Redacted<String>),
}

/// One admission request: the package, where it is going, and the user's option choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmissionRequest {
    pub package: PluginPackageV2,
    pub target_scope: InstallScope,
    pub option_values: BTreeMap<String, OptionValue>,
    pub credential_bindings: BTreeMap<String, SecretBinding>,
}

// ── diagnostics ──────────────────────────────────────────────────────────────────────────

/// Why a relative path is not acceptable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PathViolation {
    Empty,
    ControlCharacter,
    Backslash,
    Absolute,
    Traversal,
    NonCanonicalSegment,
}

/// A grammar feature gated by kernel revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KernelFeature {
    NativeHostCode,
}

/// Closed set of admission findings.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AdmissionDiagnosticCode {
    /// The definition breaks the kernel's grammar; the pointer is the kernel's.
    Definition(KernelErrorCode),
    UnsupportedKernelRevision {
        required: u32,
        supported: u32,
    },
    InvalidKernelRevision,
    FeatureRequiresKernelRevision {
        feature: KernelFeature,
        required: u32,
        declared: u32,
    },
    InvalidPackageId,
    InvalidName,
    InvalidDisplayName,
    NoInstallScopes,
    DuplicateInstallScope,
    ScopeNotSupported {
        requested: ScopeKind,
    },
    InvalidArchivePath(PathViolation),
    DuplicatePath,
    CaseCollision {
        other: String,
    },
    AncestorNotDirectory {
        ancestor: String,
    },
    InvalidMode {
        mode: u32,
    },
    SymlinkTargetInvalid,
    SymlinkEscape,
    SymlinkCycle,
    SymlinkInHostCodePackage,
    ContentDigestMismatch {
        declared: ContentDigest,
        computed: ContentDigest,
    },
    /// The declared digest differs from the computed one and the kernel's order of these two
    /// paths depends on a character this validator cannot collate, so it cannot tell a different
    /// node order from different content. The package is refused either way.
    PathCollationUnsupported {
        first: String,
        second: String,
    },
    TooManyComponents {
        max: usize,
        found: usize,
    },
    InvalidComponentId,
    DuplicateComponentId,
    InvalidComponentSource(PathViolation),
    ComponentSourceMissing,
    SkillSourceNotSkillManifest,
    HostCodeDeclarationMissing,
    HostCodeNotAllowedForKind,
    RuntimeNotAllowedForKind {
        runtime: NativeRuntime,
    },
    HostCodeSourceKeyMissing,
    PolicyResourcesUndeclared,
    WildcardPrivilege,
    InvalidPolicyResource,
    DuplicatePolicyResource,
    NativeRuntimeRequiresFirstParty,
    HostCodeRiskMismatch {
        declared: bool,
        actual: bool,
    },
    OptionDefaultTypeMismatch,
    SensitiveOptionDefault,
    UnknownOption,
    OptionTypeMismatch {
        expected: OptionKind,
    },
    SecretInPlainOption,
    CredentialBindingForPlainOption,
    EmptyCredentialBinding,
    MissingRequiredOption,
    MissingRequiredCredential,
}

/// One finding: a JSON-pointer-style location and its code. Never carries a secret value.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AdmissionDiagnostic {
    pub pointer: String,
    pub code: AdmissionDiagnosticCode,
}

/// A rejected admission; `diagnostics` is never empty, sorted and free of duplicates.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("package admission rejected with {} diagnostic(s)", diagnostics.len())]
pub struct AdmissionRejection {
    pub diagnostics: Vec<AdmissionDiagnostic>,
}

impl AdmissionRejection {
    pub fn has(&self, code: &AdmissionDiagnosticCode) -> bool {
        self.diagnostics.iter().any(|item| &item.code == code)
    }
}

// ── admitted result ──────────────────────────────────────────────────────────────────────

/// One admitted component with its normalised runtime declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedComponent {
    pub id: String,
    pub kind: ComponentKind,
    pub runtime: Option<NativeRuntime>,
    pub host_code_source_key: Option<String>,
    pub policy_resources: Vec<PolicyResource>,
}

/// A package that passed admission, with its effective option values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedPackage {
    pub id: PackageId,
    pub version: String,
    pub scope: InstallScope,
    pub content: ContentDigest,
    pub host_code: bool,
    pub components: Vec<AdmittedComponent>,
    /// Non-secret option values, defaults filled in.
    pub options: BTreeMap<String, OptionValue>,
    pub credential_bindings: BTreeMap<String, SecretBinding>,
}

impl AdmittedPackage {
    /// The ledger record this admission commits.
    pub fn installed(&self, enabled: bool) -> InstalledPackage {
        InstalledPackage { id: self.id.clone(), scope: self.scope.clone(), content: self.content, enabled }
    }
}

// ── content digest ───────────────────────────────────────────────────────────────────────

/// Canonical JSON (sorted keys) of one tree node, as `canonicalJson` in
/// `packages/codepuppy-kernel/src/canonical-json.ts` writes a `TreeNode`.
fn canonical_node(entry: &ArchiveEntry, out: &mut String) {
    let text = |value: &str| serde_json::to_string(value).unwrap_or_default();
    let path = text(&entry.path);
    let node = match &entry.node {
        ArchiveNode::Directory { mode } => format!(r#"{{"kind":"directory","mode":{mode},"path":{path}}}"#),
        ArchiveNode::File { mode, bytes, digest } => format!(
            r#"{{"bytes":{bytes},"digest":"sha256:{}","kind":"file","mode":{mode},"path":{path}}}"#,
            digest.to_hex()
        ),
        ArchiveNode::Symlink { target } => {
            format!(r#"{{"kind":"symlink","path":{path},"target":{}}}"#, text(target))
        }
    };
    out.push_str(&node);
}

/// The archive entries in the kernel's node order.
fn kernel_sorted(archive: &[ArchiveEntry]) -> Vec<&ArchiveEntry> {
    let mut sorted: Vec<&ArchiveEntry> = archive.iter().collect();
    sorted.sort_by(|a, b| tree_order::kernel_order(&a.path, &b.path));
    sorted
}

/// Package content digest, byte for byte `pluginTreeDigest` of the kernel
/// (`packages/codepuppy-kernel/src/plugin-package.ts`): the nodes sorted by `localeCompare` of
/// their paths, the canonical JSON array of the sorted nodes, SHA-256. The order is exact for
/// printable-ASCII paths; see [`unresolved_tree_order`] for the rest.
pub fn package_content_digest(archive: &[ArchiveEntry]) -> ContentDigest {
    let mut canonical = String::from("[");
    for (index, entry) in kernel_sorted(archive).into_iter().enumerate() {
        if index > 0 {
            canonical.push(',');
        }
        canonical_node(entry, &mut canonical);
    }
    canonical.push(']');
    ContentDigest::new(sha256(canonical.as_bytes()))
}

/// Two paths whose kernel order depends on a character the validator cannot collate (accented
/// letters, Han, Hangul and other non-ASCII text); `None` when [`package_content_digest`] is
/// exactly the kernel's digest.
pub fn unresolved_tree_order(archive: &[ArchiveEntry]) -> Option<(String, String)> {
    let paths: Vec<&str> = kernel_sorted(archive).into_iter().map(|entry| entry.path.as_str()).collect();
    tree_order::undecided_pair(&paths).map(|(first, second)| (first.to_owned(), second.to_owned()))
}

// ── path rules ───────────────────────────────────────────────────────────────────────────

fn starts_with_drive(value: &str) -> bool {
    let mut chars = value.chars();
    matches!((chars.next(), chars.next()), (Some(drive), Some(':')) if drive.is_ascii_alphabetic())
}

/// Checks a package-relative path: `pluginRelativePath` of the kernel, and no control characters,
/// which Windows cannot store in a file name.
pub fn check_relative_path(value: &str) -> Result<(), PathViolation> {
    if value.chars().any(char::is_control) {
        return Err(PathViolation::ControlCharacter);
    }
    check_kernel_path(value)
}

/// `pluginRelativePath` of the kernel: non-empty, no NUL or backslashes, not absolute or
/// drive-qualified, and every `/`-separated segment non-empty and not `.` or `..`.
pub(crate) fn check_kernel_path(value: &str) -> Result<(), PathViolation> {
    if value.is_empty() {
        return Err(PathViolation::Empty);
    }
    if value.contains('\0') {
        return Err(PathViolation::ControlCharacter);
    }
    if value.contains('\\') {
        return Err(PathViolation::Backslash);
    }
    if value.starts_with('/') || starts_with_drive(value) {
        return Err(PathViolation::Absolute);
    }
    for segment in value.split('/') {
        if segment == ".." {
            return Err(PathViolation::Traversal);
        }
        if segment.is_empty() || segment == "." {
            return Err(PathViolation::NonCanonicalSegment);
        }
    }
    Ok(())
}

fn invalid_symlink_target(target: &str) -> bool {
    target.is_empty()
        || target.starts_with('/')
        || starts_with_drive(target)
        || target.contains('\\')
        || target.contains('\0')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SymlinkFault {
    Escape,
    Cycle,
    InvalidTarget,
}

enum Pending {
    Part(String),
    End(String),
}

/// Resolves `parts` against `resolved` inside the package, expanding declared symlinks.
/// End markers keep cycle detection local to one expansion; finite reuse of a link is valid.
fn resolve_package_path(
    parts: &[&str],
    symlinks: &BTreeMap<&str, &str>,
    mut resolved: Vec<String>,
    mut active: BTreeSet<String>,
) -> Result<Vec<String>, SymlinkFault> {
    let mut pending: Vec<Pending> = parts.iter().rev().map(|part| Pending::Part((*part).to_owned())).collect();
    let mut expansions = 0usize;
    while let Some(next) = pending.pop() {
        let part = match next {
            Pending::End(path) => {
                active.remove(&path);
                continue;
            }
            Pending::Part(part) => part,
        };
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if resolved.pop().is_none() {
                return Err(SymlinkFault::Escape);
            }
            continue;
        }
        let mut joined = resolved.join("/");
        if !joined.is_empty() {
            joined.push('/');
        }
        joined.push_str(&part);
        let Some(target) = symlinks.get(joined.as_str()) else {
            resolved.push(part);
            continue;
        };
        if invalid_symlink_target(target) {
            return Err(SymlinkFault::InvalidTarget);
        }
        expansions = expansions.saturating_add(1);
        if active.contains(&joined) || expansions > MAX_SYMLINK_EXPANSIONS {
            return Err(SymlinkFault::Cycle);
        }
        active.insert(joined.clone());
        pending.push(Pending::End(joined));
        pending.extend(target.split('/').rev().map(|segment| Pending::Part(segment.to_owned())));
    }
    Ok(resolved)
}

/// Why the symlink at `path` pointing at `target` does not stay inside the package.
pub(crate) fn symlink_fault(path: &str, target: &str, symlinks: &BTreeMap<&str, &str>) -> Option<SymlinkFault> {
    if invalid_symlink_target(target) {
        return Some(SymlinkFault::InvalidTarget);
    }
    let segments: Vec<&str> = path.split('/').collect();
    let parent_parts = segments.get(..segments.len().saturating_sub(1)).unwrap_or(&[]);
    let parent = match resolve_package_path(parent_parts, symlinks, Vec::new(), BTreeSet::new()) {
        Ok(parent) => parent,
        Err(fault) => return Some(fault),
    };
    let target_parts: Vec<&str> = target.split('/').collect();
    resolve_package_path(&target_parts, symlinks, parent, BTreeSet::from([path.to_owned()])).err()
}

// ── field grammars ───────────────────────────────────────────────────────────────────────

pub(crate) fn package_id_form(value: &str) -> bool {
    let Some((provider, name)) = value.split_once(':') else {
        return false;
    };
    let provider_ok = provider.len() <= 32
        && provider.bytes().next().is_some_and(|byte| byte.is_ascii_lowercase())
        && provider.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    let name_ok = name.len() <= 128
        && name.bytes().next().is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-'));
    provider_ok && name_ok
}

/// `^[first][rest]{0,max-1}$` over ASCII bytes.
fn ascii_token(value: &str, max: usize, first: fn(u8) -> bool, rest: fn(u8) -> bool) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= max
        && bytes.first().copied().is_some_and(first)
        && bytes.iter().skip(1).copied().all(rest)
}

pub(crate) fn extension_name(value: &str) -> bool {
    ascii_token(
        value,
        64,
        |byte| byte.is_ascii_alphanumeric(),
        |byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'),
    )
}

fn component_id_form(value: &str) -> bool {
    ascii_token(
        value,
        128,
        |byte| byte.is_ascii_alphanumeric(),
        |byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'@'),
    )
}

fn env_name_form(value: &str) -> bool {
    ascii_token(
        value,
        256,
        |byte| byte.is_ascii_alphabetic() || byte == b'_',
        |byte| byte.is_ascii_alphanumeric() || byte == b'_',
    )
}

/// One line of text: not blank, at most `limit` characters, no control characters.
fn plain_line(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= limit && !value.chars().any(char::is_control)
}

fn has_wildcard(value: &str) -> bool {
    value.contains('*') || value.contains('?')
}

fn network_host_form(value: &str) -> bool {
    let (host, port) = match value.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (value, None),
    };
    let port_ok = port.is_none_or(|port| {
        !port.is_empty()
            && port.len() <= 5
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|number| number > 0)
    });
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    port_ok && host_ok
}

/// Escapes one JSON pointer segment; control characters are shown escaped, never raw.
fn segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            other if other.is_control() => out.extend(other.escape_default()),
            other => out.push(other),
        }
    }
    out
}

// ── validation ───────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct Findings(BTreeSet<AdmissionDiagnostic>);

impl Findings {
    fn push(&mut self, pointer: impl Into<String>, code: AdmissionDiagnosticCode) {
        self.0.insert(AdmissionDiagnostic { pointer: pointer.into(), code });
    }

    fn into_result(self) -> Result<(), AdmissionRejection> {
        if self.0.is_empty() {
            return Ok(());
        }
        Err(AdmissionRejection { diagnostics: self.0.into_iter().collect() })
    }
}

fn check_metadata(pkg: &PluginPackageV2, findings: &mut Findings) {
    use AdmissionDiagnosticCode as Code;
    if pkg.min_kernel_revision == 0 {
        findings.push("/requires/kernelRevision", Code::InvalidKernelRevision);
    }
    if !package_id_form(pkg.id.as_str()) {
        findings.push("/id", Code::InvalidPackageId);
    }
    if !extension_name(&pkg.name) {
        findings.push("/name", Code::InvalidName);
    }
    if pkg.display_name.as_deref().is_some_and(|name| name.is_empty() || name.encode_utf16().count() > 256) {
        findings.push("/presentation/displayName", Code::InvalidDisplayName);
    }
}

fn check_scopes(pkg: &PluginPackageV2, target: &InstallScope, findings: &mut Findings) {
    use AdmissionDiagnosticCode as Code;
    if pkg.scopes.is_empty() {
        findings.push("/scopes", Code::NoInstallScopes);
    }
    let unique: BTreeSet<ScopeKind> = pkg.scopes.iter().copied().collect();
    if unique.len() != pkg.scopes.len() {
        findings.push("/scopes", Code::DuplicateInstallScope);
    }
    let requested = ScopeKind::of(target);
    if !pkg.scopes.is_empty() && !unique.contains(&requested) {
        findings.push("/scopes", Code::ScopeNotSupported { requested });
    }
}

/// Validates the archive and returns the non-directory entries by exact path.
fn check_archive<'a>(
    archive: &'a [ArchiveEntry],
    host_code: bool,
    findings: &mut Findings,
) -> BTreeMap<&'a str, &'a ArchiveNode> {
    use AdmissionDiagnosticCode as Code;
    let mut sorted: Vec<&ArchiveEntry> = archive.iter().collect();
    sorted.sort_by(|left, right| left.path.cmp(&right.path));
    let mut nodes: BTreeMap<&str, &ArchiveNode> = BTreeMap::new();
    for entry in sorted {
        let pointer = format!("/archive/{}", segment(&entry.path));
        if let Err(violation) = check_relative_path(&entry.path) {
            findings.push(pointer, Code::InvalidArchivePath(violation));
            continue;
        }
        if nodes.contains_key(entry.path.as_str()) {
            findings.push(pointer, Code::DuplicatePath);
            continue;
        }
        match &entry.node {
            ArchiveNode::Directory { mode } | ArchiveNode::File { mode, .. } if *mode > MAX_MODE => {
                findings.push(pointer.clone(), Code::InvalidMode { mode: *mode });
            }
            ArchiveNode::Symlink { .. } if host_code => {
                findings.push(pointer.clone(), Code::SymlinkInHostCodePackage);
            }
            _ => {}
        }
        nodes.insert(entry.path.as_str(), &entry.node);
    }

    // Case-insensitive collisions over every declared path and every implied ancestor.
    let mut folded: BTreeMap<String, String> = BTreeMap::new();
    for path in nodes.keys() {
        let mut prefix = String::new();
        for (index, part) in path.split('/').enumerate() {
            if index > 0 {
                prefix.push('/');
            }
            prefix.push_str(part);
            match folded.get(&prefix.to_lowercase()) {
                Some(existing) if existing != &prefix => {
                    findings.push(
                        format!("/archive/{}", segment(&prefix)),
                        Code::CaseCollision { other: existing.clone() },
                    );
                }
                Some(_) => {}
                None => {
                    folded.insert(prefix.to_lowercase(), prefix.clone());
                }
            }
        }
    }

    // A file or symlink cannot be the ancestor of another declared entry.
    for path in nodes.keys() {
        let mut ancestor = String::new();
        let parts: Vec<&str> = path.split('/').collect();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            if !ancestor.is_empty() {
                ancestor.push('/');
            }
            ancestor.push_str(part);
            if nodes.get(ancestor.as_str()).is_some_and(|node| !matches!(node, ArchiveNode::Directory { .. })) {
                findings.push(
                    format!("/archive/{}", segment(path)),
                    Code::AncestorNotDirectory { ancestor: ancestor.clone() },
                );
                break;
            }
        }
    }

    let symlinks: BTreeMap<&str, &str> = nodes
        .iter()
        .filter_map(|(path, node)| match node {
            ArchiveNode::Symlink { target } => Some((*path, target.as_str())),
            _ => None,
        })
        .collect();
    for (path, target) in &symlinks {
        let pointer = format!("/archive/{}", segment(path));
        match symlink_fault(path, target, &symlinks) {
            None if target.chars().any(char::is_control) => findings.push(pointer, Code::SymlinkTargetInvalid),
            Some(SymlinkFault::InvalidTarget) => findings.push(pointer, Code::SymlinkTargetInvalid),
            Some(SymlinkFault::Escape) => findings.push(pointer, Code::SymlinkEscape),
            Some(SymlinkFault::Cycle) => findings.push(pointer, Code::SymlinkCycle),
            None => {}
        }
    }

    nodes.retain(|_, node| !matches!(node, ArchiveNode::Directory { .. }));
    nodes
}

fn check_policy_resources(pointer: &str, resources: &[PolicyResource], findings: &mut Findings) -> Vec<PolicyResource> {
    use AdmissionDiagnosticCode as Code;
    let mut seen = BTreeSet::new();
    for resource in resources {
        let (wildcard, valid) = match resource {
            PolicyResource::Network { host } => {
                (has_wildcard(host) || host == "0.0.0.0" || host.starts_with("0.0.0.0:"), network_host_form(host))
            }
            PolicyResource::Filesystem { relative, .. } => {
                (has_wildcard(relative), relative.is_empty() || check_relative_path(relative).is_ok())
            }
            PolicyResource::Env { name } => (has_wildcard(name), env_name_form(name)),
        };
        if wildcard {
            findings.push(format!("{pointer}/policyResources"), Code::WildcardPrivilege);
        } else if !valid {
            findings.push(format!("{pointer}/policyResources"), Code::InvalidPolicyResource);
        } else if !seen.insert(resource.clone()) {
            findings.push(format!("{pointer}/policyResources"), Code::DuplicatePolicyResource);
        }
    }
    seen.into_iter().collect()
}

/// Kinds that may declare host code. Only an engine plugin must: hooks and monitors run as
/// sandboxed child processes, not in the engine (ADR-040#host-code), so the kernel's definitions
/// declare nothing for them.
const fn executable_kind(kind: ComponentKind) -> bool {
    matches!(kind, ComponentKind::Plugin | ComponentKind::Hook | ComponentKind::Monitor)
}

fn check_components(
    pkg: &PluginPackageV2,
    contents: &BTreeMap<&str, &ArchiveNode>,
    findings: &mut Findings,
) -> Vec<AdmittedComponent> {
    use AdmissionDiagnosticCode as Code;
    if pkg.components.len() > MAX_COMPONENTS {
        findings.push("/components", Code::TooManyComponents { max: MAX_COMPONENTS, found: pkg.components.len() });
    }
    let mut ids = BTreeSet::new();
    let mut admitted = Vec::with_capacity(pkg.components.len());
    for component in &pkg.components {
        let pointer = format!("/components/{}", segment(&component.id));
        if !component_id_form(&component.id) {
            findings.push(pointer.clone(), Code::InvalidComponentId);
        }
        if !ids.insert(component.id.as_str()) {
            findings.push(pointer.clone(), Code::DuplicateComponentId);
        }
        match check_relative_path(&component.source_path) {
            Err(violation) => findings.push(format!("{pointer}/sourcePath"), Code::InvalidComponentSource(violation)),
            Ok(()) if !contents.contains_key(component.source_path.as_str()) => {
                findings.push(format!("{pointer}/sourcePath"), Code::ComponentSourceMissing);
            }
            Ok(()) => {}
        }
        if component.kind == ComponentKind::Skill
            && component.source_path.rsplit('/').next().is_none_or(|name| name != SKILL_MANIFEST_NAME)
        {
            findings.push(format!("{pointer}/sourcePath"), Code::SkillSourceNotSkillManifest);
        }
        let mut record = AdmittedComponent {
            id: component.id.clone(),
            kind: component.kind,
            runtime: None,
            host_code_source_key: None,
            policy_resources: Vec::new(),
        };
        match (&component.host_code, executable_kind(component.kind)) {
            (None, _) if component.kind == ComponentKind::Plugin => {
                findings.push(format!("{pointer}/hostCode"), Code::HostCodeDeclarationMissing);
            }
            (None, _) => {}
            (Some(_), false) => findings.push(format!("{pointer}/hostCode"), Code::HostCodeNotAllowedForKind),
            (Some(decl), true) => {
                let at = format!("{pointer}/hostCode");
                if decl.runtime == NativeRuntime::OpenCodePlugin && component.kind != ComponentKind::Plugin {
                    findings.push(at.clone(), Code::RuntimeNotAllowedForKind { runtime: decl.runtime });
                }
                if decl.runtime == NativeRuntime::HostCode {
                    if pkg.min_kernel_revision < NATIVE_HOST_CODE_KERNEL_REVISION {
                        findings.push(
                            "/requires/kernelRevision",
                            Code::FeatureRequiresKernelRevision {
                                feature: KernelFeature::NativeHostCode,
                                required: NATIVE_HOST_CODE_KERNEL_REVISION,
                                declared: pkg.min_kernel_revision,
                            },
                        );
                    }
                    if !pkg.ownership.first_party() {
                        findings.push(at.clone(), Code::NativeRuntimeRequiresFirstParty);
                    }
                }
                match decl.host_code_source_key.as_deref() {
                    Some(key) if plain_line(key, 1024) => record.host_code_source_key = Some(key.to_owned()),
                    _ => findings.push(format!("{at}/hostCodeSourceKey"), Code::HostCodeSourceKeyMissing),
                }
                match &decl.policy_resources {
                    None => findings.push(format!("{at}/policyResources"), Code::PolicyResourcesUndeclared),
                    Some(resources) => record.policy_resources = check_policy_resources(&at, resources, findings),
                }
                record.runtime = Some(decl.runtime);
            }
        }
        admitted.push(record);
    }
    let actual = pkg.components.iter().any(|component| component.host_code.is_some());
    if actual != pkg.risk_host_code {
        findings.push("/risk/hostCode", Code::HostCodeRiskMismatch { declared: pkg.risk_host_code, actual });
    }
    admitted
}

fn check_option_schema(pkg: &PluginPackageV2, findings: &mut Findings) {
    use AdmissionDiagnosticCode as Code;
    for (key, spec) in &pkg.options {
        let pointer = format!("/options/{}", segment(key));
        match &spec.default {
            Some(_) if spec.sensitive => findings.push(pointer, Code::SensitiveOptionDefault),
            Some(value) if value.kind() != spec.kind => findings.push(pointer, Code::OptionDefaultTypeMismatch),
            _ => {}
        }
    }
}

fn check_option_values(request: &AdmissionRequest, findings: &mut Findings) -> BTreeMap<String, OptionValue> {
    use AdmissionDiagnosticCode as Code;
    let specs = &request.package.options;
    let mut effective = BTreeMap::new();
    for (key, value) in &request.option_values {
        let pointer = format!("/optionValues/{}", segment(key));
        match specs.get(key) {
            None => findings.push(pointer, Code::UnknownOption),
            Some(spec) if spec.sensitive => findings.push(pointer, Code::SecretInPlainOption),
            Some(spec) if value.kind() != spec.kind => {
                findings.push(pointer, Code::OptionTypeMismatch { expected: spec.kind });
            }
            Some(_) => {
                effective.insert(key.clone(), value.clone());
            }
        }
    }
    for (key, binding) in &request.credential_bindings {
        let pointer = format!("/credentialBindings/{}", segment(key));
        match specs.get(key) {
            None => findings.push(pointer, Code::UnknownOption),
            Some(spec) if !spec.sensitive => findings.push(pointer, Code::CredentialBindingForPlainOption),
            Some(_) => {
                if let SecretBinding::Inline(value) = binding
                    && value.expose_secret().is_empty()
                {
                    findings.push(pointer, Code::EmptyCredentialBinding);
                }
            }
        }
    }
    for (key, spec) in specs {
        let pointer = format!("/options/{}", segment(key));
        if spec.sensitive {
            if spec.required && !request.credential_bindings.contains_key(key) {
                findings.push(pointer, Code::MissingRequiredCredential);
            }
            continue;
        }
        if !effective.contains_key(key) {
            match &spec.default {
                Some(default) if default.kind() == spec.kind => {
                    effective.insert(key.clone(), default.clone());
                }
                _ if spec.required => findings.push(pointer, Code::MissingRequiredOption),
                _ => {}
            }
        }
    }
    effective
}

/// What holds of a package whatever its options are set to.
#[derive(Debug)]
pub(crate) struct AdmittedContent {
    pub content: ContentDigest,
    pub host_code: bool,
    components: Vec<AdmittedComponent>,
}

/// Validates a package without the user's options: installing comes first, and an option that is
/// still unset is the user's to fill in afterwards.
pub(crate) fn validate_definition(
    pkg: &PluginPackageV2,
    target: &InstallScope,
) -> Result<AdmittedContent, AdmissionRejection> {
    check_kernel_revision(pkg.min_kernel_revision)?;
    let mut findings = Findings::default();
    let admitted = check_definition(pkg, target, &mut findings);
    findings.into_result().map(|()| admitted)
}

/// A package requiring a newer kernel is rejected with that single finding before any other field
/// is interpreted.
pub(crate) fn check_kernel_revision(required: u32) -> Result<(), AdmissionRejection> {
    if required <= KERNEL_REVISION {
        return Ok(());
    }
    Err(AdmissionRejection {
        diagnostics: vec![AdmissionDiagnostic {
            pointer: String::from("/requires/kernelRevision"),
            code: AdmissionDiagnosticCode::UnsupportedKernelRevision { required, supported: KERNEL_REVISION },
        }],
    })
}

fn check_definition(pkg: &PluginPackageV2, target: &InstallScope, findings: &mut Findings) -> AdmittedContent {
    check_metadata(pkg, findings);
    check_scopes(pkg, target, findings);
    let host_code = pkg.components.iter().any(|component| component.host_code.is_some());
    let contents = check_archive(&pkg.archive, host_code, findings);
    let computed = package_content_digest(&pkg.archive);
    if computed != pkg.content_digest {
        let code = match unresolved_tree_order(&pkg.archive) {
            Some((first, second)) => AdmissionDiagnosticCode::PathCollationUnsupported { first, second },
            None => AdmissionDiagnosticCode::ContentDigestMismatch { declared: pkg.content_digest, computed },
        };
        findings.push("/contentDigest", code);
    }
    let components = check_components(pkg, &contents, findings);
    check_option_schema(pkg, findings);
    AdmittedContent { content: computed, host_code, components }
}

/// Validates one admission request, the user's options included.
pub fn validate_package(request: &AdmissionRequest) -> Result<AdmittedPackage, AdmissionRejection> {
    let pkg = &request.package;
    check_kernel_revision(pkg.min_kernel_revision)?;
    let mut findings = Findings::default();
    let AdmittedContent { content, host_code, components } =
        check_definition(pkg, &request.target_scope, &mut findings);
    let options = check_option_values(request, &mut findings);
    findings.into_result()?;
    Ok(AdmittedPackage {
        id: pkg.id.clone(),
        version: pkg.version.clone(),
        scope: request.target_scope.clone(),
        content,
        host_code,
        components,
        options,
        credential_bindings: request.credential_bindings.clone(),
    })
}

#[cfg(test)]
mod tests;
