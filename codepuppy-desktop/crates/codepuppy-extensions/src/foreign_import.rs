//! Pure domain rules for one-click Claude Code / Codex takeover imports (U-37):
//! * Which discovered entry gets which install name (`assign_install_names`, `apply_install_name`).
//! * Existing-entry projection, unified content fingerprinting, and idempotency against double
//!   presses (`project_existing_entries`, `content_fingerprint_of`, `decide_foreign_install`).
//! * Batch execution and retry semantics: a single failing entry never stops the rest of the batch,
//!   a second press while importing is ignored, and after a partial failure rescanning keeps already
//!   imported entries settled while re-selecting only the failed entries for the next press
//!   (`ForeignImportSession`, `ForeignBatchRunner`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{CanonicalDirectory, InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, Sha256Hasher};
use codepuppy_contracts::storage::StorageFailure;
use serde_json::{Value, json};

use crate::admission::{LedgerEntryKind, canonical_json};
use crate::conversion::ConvertedPlugin;
use crate::conversion::local::{LocalFile, package_name};
use crate::foreign::folders::{InFolders, InnerFolder};
use crate::foreign::{
    EntryOutcome, ExistingEntry, ExistingMatch, ExtractedSecret, FileContent, ForeignEntry, ForeignIdentity,
    ForeignKind, ForeignScope, ForeignTool, NameConflict, PlaceId, PlaceLayout, PlaceRoot, ScanInput, ScanReport,
    SourceFile, SourceToolFilter, StoredToolFilter, UnimportableReason, UnmappedField, Unread,
    codex_referenced_agent_files, places, scan_beside,
};
use crate::governance::{
    HeldPackage, InstallConsent, InstallDecision, InstallInputs, McpSkillConsentState, RemovalStamp, RemovalTracker,
    decide_install,
};
use crate::host_names::is_ours;
use crate::key::PackageKey;
use crate::secrets::{MAX_SECRET_BYTES, PackageSecretView, SecretState};
use crate::settings::SettingRefusal;
use crate::sources::desk::Wanted;
use crate::sources::{Found, SourcePorts};

/// Package option key storing a foreign entry's content fingerprint as a fallback when its secrets
/// are not currently opened (disabled package or locked key store).
pub const FOREIGN_FINGERPRINT_OPTION: &str = "_codepuppy_foreign_fingerprint";

/// Package option key storing a foreign MCP server's canonical [`SourceToolFilter`] when present.
pub const FOREIGN_TOOL_FILTER_OPTION: &str = "_codepuppy_foreign_tool_filter";

/// One-way SHA-256 digest of a redacted secret value, matching [`crate::foreign::SecretValue::digest`].
pub fn secret_digest(value: &Redacted<String>) -> Sha256Digest {
    Sha256Digest::hash_bytes(value.expose_secret().as_bytes())
}

/// Content fingerprint covering a foreign package's canonical manifest digest and every extracted
/// credential digest (by sorted entry id).
pub fn content_fingerprint_of(manifest_digest: Sha256Digest, need_digests: &[(&str, Sha256Digest)]) -> Sha256Digest {
    content_fingerprint_of_with_filter(manifest_digest, need_digests, None)
}

/// [`content_fingerprint_of`] extended with an optional canonical [`SourceToolFilter`] JSON document.
/// When `tool_filter_json` is `None`, the digest is byte-for-byte identical to [`content_fingerprint_of`].
pub fn content_fingerprint_of_with_filter(
    manifest_digest: Sha256Digest,
    need_digests: &[(&str, Sha256Digest)],
    tool_filter_json: Option<&str>,
) -> Sha256Digest {
    let mut hasher = Sha256Hasher::new();
    hasher.update(b"codepuppy.foreign.content.v2\0");
    hasher.update(manifest_digest.as_bytes());
    hasher.update(b"\0secrets\0");
    let mut ordered: Vec<(&str, Sha256Digest)> = need_digests.to_vec();
    ordered.sort_by(|left, right| left.0.cmp(right.0));
    for (need_id, digest) in ordered {
        hasher.update(need_id.as_bytes());
        hasher.update(b"\0");
        hasher.update(digest.as_bytes());
        hasher.update(b"\0");
    }
    if let Some(filter) = tool_filter_json.filter(|text| !text.is_empty()) {
        hasher.update(b"\0tool_filter\0");
        hasher.update(filter.as_bytes());
    }
    hasher.finalize()
}

pub(crate) fn compute_entry_fingerprint(
    definition: &Value,
    extracted: &[ExtractedSecret],
    tool_filter: &SourceToolFilter,
) -> Sha256Digest {
    let manifest_digest = Sha256Digest::hash_bytes(canonical_json(definition).as_bytes());
    let need_digests: Vec<(&str, Sha256Digest)> =
        extracted.iter().map(|item| (item.need_id.as_str(), item.value.digest())).collect();
    let filter_json = tool_filter.canonical_json_opt();
    content_fingerprint_of_with_filter(manifest_digest, &need_digests, filter_json.as_deref())
}

/// The content fingerprint of a whole plugin: its definition alone. What it asks for besides is the user's to fill in,
/// and says nothing about whether the other tool has another version of it by now.
pub(crate) fn plugin_fingerprint(definition: &Value) -> Sha256Digest {
    compute_entry_fingerprint(definition, &[], &SourceToolFilter::default())
}

/// Whether `entry` can be chosen for a batch (new, changed, or same-identity — never unchanged or unimportable). One with
/// code of its own is asked about by itself ([`ForeignImportSession::wanted`]).
pub fn can_import_entry(entry: &ForeignEntry) -> bool {
    matches!(&entry.outcome, EntryOutcome::Importable(item) if !item.runs_code())
        && !matches!(entry.existing, ExistingMatch::Unchanged)
}

fn is_valid_install_name(kind: ForeignKind, name: &str, taken: &BTreeSet<(ForeignKind, String)>) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(char::is_control)
        && !kind.part().is_some_and(|part| is_ours(part, name))
        && !taken.contains(&(kind, name.to_owned()))
}

fn sanitize_base_name(base: &str) -> String {
    let clean: String = base.chars().filter(|c| !c.is_control()).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() { String::from("entry") } else { trimmed.to_owned() }
}

/// What `entry` is installed as: by the name `wished` where nothing else has that. A plugin keeps its own, and its parts
/// get theirs as it is installed.
fn free_name(entry: &ForeignEntry, wished: &str, taken: &BTreeSet<(ForeignKind, String)>) -> String {
    if entry.kind == ForeignKind::Plugin || is_valid_install_name(entry.kind, wished, taken) {
        wished.to_owned()
    } else {
        disambiguate_name(&entry.name, entry.tool, entry.scope, entry.kind, taken)
    }
}

/// Whether `known` is `entry` as it was brought over before.
fn is_it(known: &ExistingEntry, entry: &ForeignEntry) -> bool {
    known.kind == entry.kind
        && known.package_id.as_ref().map(PackageId::as_str) == Some(entry.identity.package_id_str())
}

fn disambiguate_name(
    base: &str,
    tool: ForeignTool,
    scope: ForeignScope,
    kind: ForeignKind,
    taken: &BTreeSet<(ForeignKind, String)>,
) -> String {
    let base = sanitize_base_name(base);
    let tool_tag = match tool {
        ForeignTool::ClaudeCode => "claude",
        ForeignTool::Codex => "codex",
    };
    let scope_tag = match scope {
        ForeignScope::User => "user",
        ForeignScope::Project => "project",
    };
    let candidates = match scope {
        ForeignScope::Project => {
            [format!("{base}-{scope_tag}"), format!("{base}-{tool_tag}-{scope_tag}"), format!("{base}-{tool_tag}")]
        }
        ForeignScope::User => {
            [format!("{base}-{tool_tag}"), format!("{base}-{tool_tag}-{scope_tag}"), format!("{base}-{scope_tag}")]
        }
    };
    for candidate in candidates {
        if is_valid_install_name(kind, &candidate, taken) {
            return candidate;
        }
    }
    let mut index = 2usize;
    loop {
        let candidate = format!("{base}-{tool_tag}-{index}");
        if is_valid_install_name(kind, &candidate, taken) {
            return candidate;
        }
        index = index.saturating_add(1);
    }
}

/// Decides which install name each discovered importable entry receives, preserving previously
/// imported names for matching `package_id`s (even when a previously installed source is now
/// broken so another entry cannot steal its name), reserving unrelated installed names and built-in
/// commands, and deterministically disambiguating collisions.
pub fn assign_install_names(entries: &[ForeignEntry], existing: &[ExistingEntry]) -> BTreeMap<ForeignIdentity, String> {
    let mut taken: BTreeSet<(ForeignKind, String)> = BTreeSet::new();
    let mut assigned: BTreeMap<ForeignIdentity, String> = BTreeMap::new();
    let mut matched_existing: BTreeSet<usize> = BTreeSet::new();
    let mut matched_entries: BTreeSet<usize> = BTreeSet::new();

    // Pass 1: already-imported entries matched by stable `package_id` keep their installed name;
    // if the source is now broken, its installed name STILL stays reserved in `taken`.
    for (entry_idx, entry) in entries.iter().enumerate() {
        let Some((known_idx, known)) = existing.iter().enumerate().find(|(_, item)| is_it(item, entry)) else {
            continue;
        };
        matched_entries.insert(entry_idx);
        matched_existing.insert(known_idx);
        if matches!(entry.outcome, EntryOutcome::Importable(_)) {
            let chosen = free_name(entry, &known.name, &taken);
            taken.insert((entry.kind, chosen.clone()));
            assigned.insert(entry.identity.clone(), chosen);
        } else {
            taken.insert((known.kind, known.name.clone()));
        }
    }

    // Reserve every unrelated already-installed component name so new imports never overwrite them.
    for (known_idx, known) in existing.iter().enumerate() {
        if !matched_existing.contains(&known_idx) {
            taken.insert((known.kind, known.name.clone()));
        }
    }

    // Pass 2: assign names for new importable entries, disambiguating conflicts deterministically.
    for (entry_idx, entry) in entries.iter().enumerate() {
        if matched_entries.contains(&entry_idx) || !matches!(entry.outcome, EntryOutcome::Importable(_)) {
            continue;
        }
        let chosen = free_name(entry, &entry.name, &taken);
        taken.insert((entry.kind, chosen.clone()));
        assigned.insert(entry.identity.clone(), chosen);
    }

    assigned
}

/// Resolves `invocation.agent` references across the batch so a command referencing an agent that
/// was renamed during conflict disambiguation follows that agent's new installed name.
fn resolve_agent_references(
    entries: &[ForeignEntry],
    assigned: &BTreeMap<ForeignIdentity, String>,
) -> BTreeMap<ForeignIdentity, String> {
    let renamed_agents: Vec<(&ForeignEntry, &str)> = entries
        .iter()
        .filter(|entry| entry.kind == ForeignKind::Agent && matches!(entry.outcome, EntryOutcome::Importable(_)))
        .filter_map(|entry| {
            let install_name = assigned.get(&entry.identity).map(String::as_str)?;
            (install_name != entry.name).then_some((entry, install_name))
        })
        .collect();
    if renamed_agents.is_empty() {
        return BTreeMap::new();
    }
    let mut out = BTreeMap::new();
    for entry in entries {
        if entry.kind != ForeignKind::Command {
            continue;
        }
        let EntryOutcome::Importable(item) = &entry.outcome else { continue };
        let Some(target) = item.plugin.definition["entries"][0]["invocation"]["agent"].as_str() else {
            continue;
        };
        let matching = |pred: &dyn Fn(&ForeignEntry) -> bool| {
            renamed_agents.iter().find(|(agent, _)| agent.name == target && pred(agent)).map(|(_, name)| *name)
        };
        let resolved = matching(&|agent| agent.tool == entry.tool && agent.scope == entry.scope)
            .or_else(|| matching(&|agent| agent.scope == entry.scope))
            .or_else(|| {
                (entry.scope == ForeignScope::Project)
                    .then(|| {
                        matching(&|agent| agent.tool == entry.tool && agent.scope == ForeignScope::User)
                            .or_else(|| matching(&|agent| agent.scope == ForeignScope::User))
                    })
                    .flatten()
            });
        if let Some(new_agent) = resolved {
            out.insert(entry.identity.clone(), new_agent.to_owned());
        }
    }
    out
}

/// Applies the chosen `install_name` to a converted plugin's package display name and primary entry.
pub fn apply_install_name(plugin: &ConvertedPlugin, install_name: &str) -> ConvertedPlugin {
    apply_install_plan(plugin, install_name, None)
}

fn apply_install_plan(plugin: &ConvertedPlugin, install_name: &str, resolved_agent: Option<&str>) -> ConvertedPlugin {
    let pkg_name = package_name(install_name);
    let current_source = plugin.definition["entries"][0]["sourceName"].as_str();
    let current_pkg = plugin.definition["name"].as_str();
    let current_agent = plugin.definition["entries"][0]["invocation"]["agent"].as_str();
    let agent_unchanged = resolved_agent.is_none_or(|target| current_agent == Some(target));
    if current_source == Some(install_name) && current_pkg == Some(pkg_name.as_str()) && agent_unchanged {
        return plugin.clone();
    }
    let mut updated = plugin.clone();
    updated.definition["name"] = Value::String(pkg_name);
    if let Some(entry) = updated.definition["entries"].as_array_mut().and_then(|arr| arr.first_mut()) {
        entry["sourceName"] = Value::String(install_name.to_owned());
        if let Some(target) = resolved_agent
            && let Some(inv) = entry.get_mut("invocation").and_then(Value::as_object_mut)
        {
            inv.insert(String::from("agent"), Value::String(target.to_owned()));
        }
    }
    updated
}

/// Produces the ready-to-install [`ConvertedPlugin`] for `entry` under `install_name`, stamping its
/// stable `local:` package id from `entry.identity` and applying any batch-resolved agent reference.
pub fn plugin_for_install(entry: &ForeignEntry, install_name: &str) -> Option<ConvertedPlugin> {
    let EntryOutcome::Importable(item) = &entry.outcome else { return None };
    if entry.kind == ForeignKind::Plugin {
        return Some(item.plugin.clone());
    }
    let mut plugin = apply_install_plan(&item.plugin, install_name, item.resolved_agent.as_deref());
    plugin.definition["id"] = Value::String(entry.identity.package_id_str().to_owned());
    Some(plugin)
}

/// Settles a whole discovered batch against `existing` in one pass: assigns every install name,
/// rewrites command-to-agent references to follow renamed agents, recomputes every content
/// fingerprint against the final installed definition, and classifies `existing` match & conflicts.
pub fn settle_batch(entries: &mut [ForeignEntry], existing: &[ExistingEntry]) {
    let assigned = assign_install_names(entries, existing);
    let resolved_agents = resolve_agent_references(entries, &assigned);

    for entry in entries.iter_mut() {
        if let Some(chosen) = assigned.get(&entry.identity) {
            entry.install_name = chosen.clone();
        }
        let install_name = entry.install_name.clone();
        let resolved_agent = resolved_agents.get(&entry.identity).cloned();
        let package_id = entry.identity.package_id_str().to_owned();
        // A whole plugin is installed as it is, and has its fingerprint.
        if entry.kind != ForeignKind::Plugin
            && let EntryOutcome::Importable(item) = &mut entry.outcome
        {
            item.resolved_agent = resolved_agent;
            let mut installed = apply_install_plan(&item.plugin, &install_name, item.resolved_agent.as_deref());
            installed.definition["id"] = Value::String(package_id);
            item.content_fingerprint =
                compute_entry_fingerprint(&installed.definition, &item.secrets, &item.tool_filter);
        }
    }

    let peers: Vec<_> = entries
        .iter()
        .map(|e| (e.kind, e.name.clone(), e.tool, e.scope, e.place, e.source_file.clone(), e.identity.clone()))
        .collect();
    for (idx, entry) in entries.iter_mut().enumerate() {
        entry.existing = ExistingMatch::New;
        entry.conflicts.clear();
        let current_fp = match &entry.outcome {
            EntryOutcome::Importable(item) => Some(item.content_fingerprint),
            EntryOutcome::Unimportable(_) => None,
        };
        for known in existing {
            if is_it(known, entry) {
                entry.existing = match (known.fingerprint, current_fp) {
                    (Some(prev), Some(fp)) if prev == fp => ExistingMatch::Unchanged,
                    (Some(prev), Some(_)) => ExistingMatch::Changed { previous: prev },
                    _ => ExistingMatch::SameIdentity,
                };
            } else if known.kind == entry.kind && known.name == entry.name {
                entry
                    .conflicts
                    .push(NameConflict::AlreadyInstalled { scope: known.scope, package_id: known.package_id.clone() });
            }
        }
        if entry.kind.part().is_some_and(|part| is_ours(part, &entry.name)) {
            entry.conflicts.push(NameConflict::BuiltinCommand);
        }
        for (other_idx, (kind, name, tool, scope, place, source_file, identity)) in peers.iter().enumerate() {
            if other_idx == idx || *kind != entry.kind || *name != entry.name {
                continue;
            }
            entry.conflicts.push(if *scope != entry.scope {
                NameConflict::UserAndProject {
                    tool: *tool,
                    scope: *scope,
                    place: *place,
                    source_file: source_file.clone(),
                    identity: identity.clone(),
                }
            } else {
                NameConflict::OtherSource {
                    tool: *tool,
                    place: *place,
                    source_file: source_file.clone(),
                    identity: identity.clone(),
                }
            });
        }
    }
}

/// One committed package projected from the ledger for [`project_existing_entries`].
pub struct CommittedForeignPackage<'a> {
    pub key: &'a PackageKey,
    pub name: &'a str,
    pub manifest_digest: Sha256Digest,
    pub components: &'a [(LedgerEntryKind, String)],
    pub declared_need_ids: &'a [&'a str],
    /// Stored secret references currently committed in `package_secrets`.
    pub committed_need_refs: &'a BTreeMap<String, String>,
    pub held_credentials: PackageSecretView<'a>,
    pub stored_fingerprint_hex: Option<&'a str>,
    pub stored_tool_filter: StoredToolFilter,
    /// False while a committed transaction for this package has not yet published its runtime snapshot.
    pub is_published: bool,
}

/// Projects committed ledger packages into [`ExistingEntry`] rows for [`crate::foreign::scan`],
/// recomputing each `local:` foreign package's fingerprint from its opened credentials (or falling
/// back to its stored fingerprint option ONLY when every declared reference still exists in
/// `package_secrets` and is waiting rather than cleared or unreadable).
pub fn project_existing_entries(packages: &[CommittedForeignPackage<'_>]) -> Vec<ExistingEntry> {
    let mut out = Vec::new();
    for package in packages {
        let scope = match &package.key.scope {
            InstallScope::Global => ForeignScope::User,
            InstallScope::Project { .. } => ForeignScope::Project,
        };
        let fingerprint = committed_fingerprint(package);
        for (kind, name) in package.components {
            let foreign_kind = match kind {
                LedgerEntryKind::Mcp => ForeignKind::McpServer,
                LedgerEntryKind::Agent => ForeignKind::Agent,
                LedgerEntryKind::Command => ForeignKind::Command,
                LedgerEntryKind::Skill => ForeignKind::Skill,
                _ => continue,
            };
            out.push(ExistingEntry {
                kind: foreign_kind,
                name: name.clone(),
                scope,
                package_id: Some(package.key.id.clone()),
                fingerprint,
            });
        }
        // The package as a whole is what a plugin of another tool may be.
        out.push(ExistingEntry {
            kind: ForeignKind::Plugin,
            name: package.name.to_owned(),
            scope,
            package_id: Some(package.key.id.clone()),
            fingerprint: package.is_published.then(|| content_fingerprint_of(package.manifest_digest, &[])),
        });
    }
    out
}

fn committed_fingerprint(package: &CommittedForeignPackage<'_>) -> Option<Sha256Digest> {
    if !package.is_published || !package.key.id.as_str().starts_with("local:") {
        return None;
    }
    let stored_filter_json = match &package.stored_tool_filter {
        StoredToolFilter::Absent => None,
        StoredToolFilter::Valid(filter) => filter.canonical_json_opt(),
        StoredToolFilter::Damaged => return None,
    };
    if package.declared_need_ids.is_empty() {
        return Some(content_fingerprint_of_with_filter(package.manifest_digest, &[], stored_filter_json.as_deref()));
    }
    // Every declared secret must still have a live reference in `package_secrets`; clearing
    // credentials removes references while leaving options untouched, so never mask that with fallback.
    if !package.declared_need_ids.iter().all(|need_id| package.committed_need_refs.contains_key(*need_id)) {
        return None;
    }
    let mut digests = Vec::with_capacity(package.declared_need_ids.len());
    let mut any_unopened = false;
    for need_id in package.declared_need_ids {
        match package.held_credentials.state(need_id) {
            Some(SecretState::Open(cred)) => {
                digests.push((*need_id, secret_digest(&cred.value)));
            }
            Some(SecretState::Unreadable) => return None,
            Some(SecretState::ToOpen | SecretState::WaitingForKeyStore | SecretState::Closed) | None => {
                any_unopened = true;
            }
        }
    }
    if !any_unopened && digests.len() == package.declared_need_ids.len() {
        return Some(content_fingerprint_of_with_filter(
            package.manifest_digest,
            &digests,
            stored_filter_json.as_deref(),
        ));
    }
    package.stored_fingerprint_hex.and_then(|hex| Sha256Digest::parse_hex(hex).ok())
}

/// Whether installing a foreign entry should commit, skip as already up to date, or stay removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignInstallDecision {
    /// Identical `(scope, package_id, content_fingerprint)` is already committed (second press / race).
    AlreadyCommitted,
    /// The user removed this package after the scan/request that started this batch; keep it removed.
    RemovedSinceAsked,
    /// Proceed with the atomic install-with-config transaction.
    Commit,
}

/// Decides through [`crate::governance::decide_install`] whether `package_id` with
/// `content_fingerprint` in `scope` needs committing, is already committed, or was removed since
/// this import was asked. The package it lies in has a fingerprint of its own, which says nothing of what is set for the part.
pub fn decide_foreign_install(
    existing: &[ExistingEntry],
    scope: ForeignScope,
    package_id: &PackageId,
    content_fingerprint: Sha256Digest,
    removed_since: bool,
) -> ForeignInstallDecision {
    let already_there = existing.iter().any(|entry| {
        entry.kind != ForeignKind::Plugin
            && entry.scope == scope
            && entry.package_id.as_ref() == Some(package_id)
            && entry.fingerprint == Some(content_fingerprint)
    });
    match decide_install(&InstallInputs {
        digest: content_fingerprint,
        runs_code: false,
        consent: InstallConsent::Definition,
        withdrawn: false,
        removed_since,
        held: already_there.then_some(HeldPackage {
            digest: content_fingerprint,
            consent: McpSkillConsentState::NotRequired,
            // Only what is published has a fingerprint.
            is_published: true,
        }),
    }) {
        InstallDecision::IsThere => ForeignInstallDecision::AlreadyCommitted,
        InstallDecision::Removed => ForeignInstallDecision::RemovedSinceAsked,
        InstallDecision::Goes
        | InstallDecision::Unpublished
        | InstallDecision::Withdrawn
        | InstallDecision::AsksUser => ForeignInstallDecision::Commit,
    }
}

/// Validates extracted credentials against the domain entry-name rules and 64 KiB raw-value cap,
/// returning the map ready for `PackageConfig`.
pub fn prepare_foreign_secrets(
    extracted: &[ExtractedSecret],
) -> Result<BTreeMap<String, Redacted<String>>, SettingRefusal> {
    let mut out = BTreeMap::new();
    for item in extracted {
        if item.need_id.trim().is_empty()
            || item.need_id.chars().any(char::is_control)
            || item.value.expose_secret().len() > MAX_SECRET_BYTES
        {
            return Err(SettingRefusal::Invalid(item.label.clone()));
        }
        out.insert(item.need_id.clone(), item.value.to_redacted());
    }
    Ok(out)
}

/// Phase of a window's foreign-setup import session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForeignImportPhase {
    #[default]
    Idle,
    Loading,
    Ready,
    Importing,
}

/// Why importing one selected foreign entry did not succeed. Never carries a secret value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignFailure {
    KeyStoreUnavailable,
    SecretTooLarge,
    ComponentConflict,
    ProjectClosed,
    WriteFailed,
    InvalidDefinition,
    /// It is not what the list said any more.
    Changed,
    Removed,
}

/// Install target scope resolved once by the foreign-import domain from a discovered entry's scope
/// and the window's scanned project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForeignTargetScope {
    User,
    Project { project: ProjectId, path: CanonicalDirectory },
}

impl ForeignTargetScope {
    pub fn install_scope(&self) -> InstallScope {
        match self {
            Self::User => InstallScope::Global,
            Self::Project { project, .. } => InstallScope::Project { project_id: project.clone() },
        }
    }

    pub const fn project_id(&self) -> Option<&ProjectId> {
        match self {
            Self::User => None,
            Self::Project { project, .. } => Some(project),
        }
    }

    pub const fn foreign_scope(&self) -> ForeignScope {
        match self {
            Self::User => ForeignScope::User,
            Self::Project { .. } => ForeignScope::Project,
        }
    }
}

/// Host/ledger error category mapped by [`ForeignFailure::from_install_error`] into a row failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignInstallErrorKind {
    Storage(StorageFailure),
    SettingRefusal,
    ComponentConflict,
    InvalidDefinition,
    Other,
}

impl ForeignFailure {
    /// Classifies an install error into the closed set of user-visible row failures.
    pub const fn from_install_error(kind: ForeignInstallErrorKind) -> Self {
        match kind {
            ForeignInstallErrorKind::Storage(StorageFailure::KeyStoreUnavailable) => Self::KeyStoreUnavailable,
            ForeignInstallErrorKind::SettingRefusal => Self::SecretTooLarge,
            ForeignInstallErrorKind::ComponentConflict => Self::ComponentConflict,
            ForeignInstallErrorKind::InvalidDefinition => Self::InvalidDefinition,
            ForeignInstallErrorKind::Storage(_) | ForeignInstallErrorKind::Other => Self::WriteFailed,
        }
    }
}

/// Persisted state and package config planned once for installing or updating a foreign entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignInstallPlan {
    pub enabled: bool,
    pub options: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, Redacted<String>>,
}

/// Plans the desired enabled state, package options (`FOREIGN_FINGERPRINT_OPTION` and
/// `FOREIGN_TOOL_FILTER_OPTION`), and validated secret values for a foreign install or update.
/// Updating an existing package preserves what the user switched on or off. Both valid and
/// damaged stored filters are explicitly cleared when the new source carries no tool limits.
pub fn plan_foreign_install_config(
    existing_enabled: Option<bool>,
    enabled_in_source: bool,
    stored_filter: &StoredToolFilter,
    secrets: &[ExtractedSecret],
    tool_filter: &SourceToolFilter,
    content_fingerprint: Sha256Digest,
) -> Result<ForeignInstallPlan, SettingRefusal> {
    let secret_map = prepare_foreign_secrets(secrets)?;
    let mut options = BTreeMap::new();
    if !secret_map.is_empty() {
        options.insert(FOREIGN_FINGERPRINT_OPTION.to_owned(), json!(content_fingerprint.to_hex()).to_string());
    }
    if let Some(filter_json) = tool_filter.canonical_json_opt() {
        options.insert(FOREIGN_TOOL_FILTER_OPTION.to_owned(), json!(filter_json).to_string());
    } else if *stored_filter != StoredToolFilter::Absent {
        options.insert(FOREIGN_TOOL_FILTER_OPTION.to_owned(), json!("").to_string());
    }
    Ok(ForeignInstallPlan { enabled: existing_enabled.unwrap_or(enabled_in_source), options, secrets: secret_map })
}

/// One chosen foreign entry scheduled in a batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignBatchItem {
    pub identity: ForeignIdentity,
    pub scope: ForeignScope,
    pub target_scope: Result<ForeignTargetScope, ForeignFailure>,
    pub install_name: String,
    pub plugin: Result<ConvertedPlugin, ForeignFailure>,
    pub extracted: Vec<ExtractedSecret>,
    pub enabled_in_source: bool,
    pub tool_filter: SourceToolFilter,
    pub content_fingerprint: Sha256Digest,
    pub removal_stamp: RemovalStamp,
    /// Where a plugin lies.
    folder: Option<String>,
}

impl ForeignBatchItem {
    pub const fn is_plugin(&self) -> bool {
        self.folder.is_some()
    }

    /// The same with the files of a plugin, as long as they are those it was listed with. Nothing is taken over of one that
    /// is another by now, or cannot be read any more: the user chose what the list said.
    pub fn read(mut self, ports: &dyn SourcePorts) -> Self {
        if let Some(folder) = &self.folder {
            match Found::kept_in(folder, self.identity.package_id_str(), &self.install_name, ports) {
                Ok(Found::Plugin(plugin))
                    if plugin_fingerprint(&plugin.made.plugin.definition) == self.content_fingerprint =>
                {
                    (self.plugin, self.extracted) = (Ok(plugin.made.plugin), plugin.made.secrets);
                }
                _ => self.plugin = Err(ForeignFailure::Changed),
            }
        }
        self
    }
}

/// Token identifying one in-flight foreign scan; only the scan currently under way may end
/// [`ForeignImportPhase::Loading`] or replace the session's report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ForeignScanToken(u64);

/// Terminal summary once every item in a [`ForeignBatchRunner`] has settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignBatchOutcome {
    AllSucceeded { imported: usize },
    Partial { imported: usize, failed: usize },
    AllFailed { failed: usize },
}

/// Domain settlement returned by [`ForeignImportSession::finish_batch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForeignBatchSettlement {
    pub outcome: ForeignBatchOutcome,
    pub close_dialog: bool,
    pub rescan: Option<ForeignScanToken>,
}

/// Deduplicated collision category of one foreign row, owned by the domain for pure binding translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignConflictKind {
    AlreadyInstalled,
    OtherSource,
    UserAndProject,
    BuiltinCommand,
}

/// Domain row status of one discovered foreign entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForeignRowState<'a> {
    Unimportable(&'a UnimportableReason),
    Imported,
    Changed,
    New,
    /// It brings code of its own: a press of its own shows what that is about and asks whether it may run.
    OwnCode {
        is_changed: bool,
    },
}

/// Settled domain facts for one row of the foreign-import list; bindings translate it 1-to-1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignRowProjection<'a> {
    pub entry: &'a ForeignEntry,
    pub state: ForeignRowState<'a>,
    pub selected: bool,
    pub disabled_in_source: bool,
    pub allowed_tools: Vec<String>,
    pub conflicts: Vec<ForeignConflictKind>,
    pub missing_env: &'a [String],
    pub unmapped_fields: &'a [UnmappedField],
    pub failure: Option<ForeignFailure>,
    pub install_scope: Option<InstallScope>,
}

/// Completed batch handed back to [`ForeignImportSession::finish_batch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignBatchCompletion {
    pub outcome: ForeignBatchOutcome,
    pub succeeded: BTreeSet<ForeignIdentity>,
    pub failures: BTreeMap<ForeignIdentity, ForeignFailure>,
}

/// Result of recording one entry's outcome in a [`ForeignBatchRunner`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForeignBatchProgress {
    /// Another entry remains in the batch; continue even if the previous entry failed.
    Continue { next: Box<ForeignBatchItem>, runner: ForeignBatchRunner },
    /// Every entry in the batch has run.
    Finished(ForeignBatchCompletion),
}

/// Drives a sequential foreign-import batch: one failing entry records its failure and lets the
/// remaining entries proceed independently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignBatchRunner {
    remaining: VecDeque<ForeignBatchItem>,
    imported: usize,
    succeeded: BTreeSet<ForeignIdentity>,
    failures: BTreeMap<ForeignIdentity, ForeignFailure>,
}

impl ForeignBatchRunner {
    /// Records the outcome of `identity` (`Ok(true)` = committed, `Ok(false)` = already committed,
    /// `Err(reason)` = failed) and hands back either the next entry to commit or the finished batch.
    pub fn record_step(
        mut self,
        identity: ForeignIdentity,
        outcome: Result<bool, ForeignFailure>,
    ) -> ForeignBatchProgress {
        match outcome {
            Ok(true) => {
                self.imported += 1;
                self.succeeded.insert(identity);
            }
            Ok(false) => {
                self.succeeded.insert(identity);
            }
            Err(reason) => {
                self.failures.insert(identity, reason);
            }
        }
        if let Some(next) = self.remaining.pop_front() {
            return ForeignBatchProgress::Continue { next: Box::new(next), runner: self };
        }
        let outcome = if self.failures.is_empty() {
            ForeignBatchOutcome::AllSucceeded { imported: self.imported }
        } else if self.imported > 0 {
            ForeignBatchOutcome::Partial { imported: self.imported, failed: self.failures.len() }
        } else {
            ForeignBatchOutcome::AllFailed { failed: self.failures.len() }
        };
        ForeignBatchProgress::Finished(ForeignBatchCompletion {
            outcome,
            succeeded: self.succeeded,
            failures: self.failures,
        })
    }
}

/// Pure domain state machine for one window's foreign-import dialog: selection defaults, rescan
/// reconciliation, double-press suppression while importing or loading, target-scope resolution,
/// row projection, and retrying only failed entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForeignImportSession {
    phase: ForeignImportPhase,
    scan_seq: u64,
    active_scan: Option<ForeignScanToken>,
    project: Option<(ProjectId, CanonicalDirectory)>,
    report: Option<ScanReport>,
    missing_env: BTreeMap<ForeignIdentity, Vec<String>>,
    install_names: BTreeMap<ForeignIdentity, String>,
    removals: RemovalTracker,
    selected: BTreeSet<ForeignIdentity>,
    failures: BTreeMap<ForeignIdentity, ForeignFailure>,
}

impl ForeignImportSession {
    pub const fn phase(&self) -> ForeignImportPhase {
        self.phase
    }

    pub const fn project(&self) -> Option<&(ProjectId, CanonicalDirectory)> {
        self.project.as_ref()
    }

    pub const fn report(&self) -> Option<&ScanReport> {
        self.report.as_ref()
    }

    pub const fn install_names(&self) -> &BTreeMap<ForeignIdentity, String> {
        &self.install_names
    }

    pub const fn selected(&self) -> &BTreeSet<ForeignIdentity> {
        &self.selected
    }

    pub const fn failures(&self) -> &BTreeMap<ForeignIdentity, ForeignFailure> {
        &self.failures
    }

    fn allocate_scan(&mut self) -> ForeignScanToken {
        self.scan_seq = self.scan_seq.wrapping_add(1);
        let token = ForeignScanToken(self.scan_seq);
        self.active_scan = Some(token);
        token
    }

    /// Starts a scan unless an import batch is already running, returning the token that owns
    /// this scan's loading state.
    pub fn begin_scan(&mut self) -> Option<ForeignScanToken> {
        if self.phase == ForeignImportPhase::Importing {
            return None;
        }
        self.phase = ForeignImportPhase::Loading;
        self.failures.clear();
        Some(self.allocate_scan())
    }

    /// Rolls back a scan whose background job could not be queued or was superseded/lost.
    /// A late receipt of an earlier scan (`token != active_scan`) changes nothing.
    pub fn cancel_scan(&mut self, token: ForeignScanToken) -> bool {
        if self.active_scan != Some(token) {
            return false;
        }
        self.active_scan = None;
        if self.phase == ForeignImportPhase::Loading {
            self.phase = if self.report.is_some() { ForeignImportPhase::Ready } else { ForeignImportPhase::Idle };
        }
        true
    }

    /// Applies an already-settled [`ScannedPlaces`] (settled once inside [`crate::foreign::scan`])
    /// for `project` ONLY when `token` matches the active scan, reconciles selection (preserving
    /// choices on rescan and re-selecting failed entries that are still importable so the user's
    /// next press retries only what failed), and moves to [`ForeignImportPhase::Ready`].
    pub fn apply_scan(
        &mut self,
        token: ForeignScanToken,
        project: Option<(ProjectId, CanonicalDirectory)>,
        scanned: ScannedPlaces,
        removals: RemovalTracker,
        preserve_selection: bool,
    ) -> bool {
        if self.active_scan != Some(token) {
            return false;
        }
        self.active_scan = None;
        let ScannedPlaces { report, missing_env } = scanned;
        let install_names: BTreeMap<ForeignIdentity, String> = report
            .entries
            .iter()
            .filter(|entry| matches!(entry.outcome, EntryOutcome::Importable(_)))
            .map(|entry| (entry.identity.clone(), entry.install_name.clone()))
            .collect();
        let had_entries = self.report.as_ref().is_some_and(|prev| !prev.entries.is_empty());
        let mut selected: BTreeSet<ForeignIdentity> = if preserve_selection && had_entries {
            report
                .entries
                .iter()
                .filter(|entry| can_import_entry(entry) && self.selected.contains(&entry.identity))
                .map(|entry| entry.identity.clone())
                .collect()
        } else {
            report.default_selection()
        };
        let still_present: BTreeSet<&ForeignIdentity> = report.entries.iter().map(|entry| &entry.identity).collect();
        self.failures.retain(|id, _| still_present.contains(id));
        for (id, reason) in &self.failures {
            if *reason != ForeignFailure::Removed
                && report.entries.iter().any(|entry| &entry.identity == id && can_import_entry(entry))
            {
                selected.insert(id.clone());
            }
        }
        self.project = project;
        self.missing_env = missing_env;
        self.install_names = install_names;
        self.removals = removals;
        self.selected = selected;
        self.report = Some(report);
        self.phase = ForeignImportPhase::Ready;
        true
    }

    /// Projects every discovered entry with its settled status, deduplicated conflict kinds,
    /// target install scope, unset environment variables, allowed tools, selection, and failure.
    pub fn rows(&self) -> Vec<ForeignRowProjection<'_>> {
        let Some(report) = &self.report else { return Vec::new() };
        report
            .entries
            .iter()
            .map(|entry| {
                let (state, disabled_in_source, allowed_tools, unmapped_fields) = match &entry.outcome {
                    EntryOutcome::Unimportable(reason) => {
                        (ForeignRowState::Unimportable(reason), false, Vec::new(), &[][..])
                    }
                    EntryOutcome::Importable(item) => {
                        let state = match entry.existing {
                            ExistingMatch::Unchanged => ForeignRowState::Imported,
                            found if item.runs_code() => {
                                ForeignRowState::OwnCode { is_changed: matches!(found, ExistingMatch::Changed { .. }) }
                            }
                            ExistingMatch::Changed { .. } => ForeignRowState::Changed,
                            ExistingMatch::New | ExistingMatch::SameIdentity => ForeignRowState::New,
                        };
                        (state, item.disabled_in_source, item.allowed_tools(), item.unmapped_fields.as_slice())
                    }
                };
                let mut conflicts = Vec::new();
                for conflict in &entry.conflicts {
                    let kind = match conflict {
                        NameConflict::AlreadyInstalled { .. } => ForeignConflictKind::AlreadyInstalled,
                        NameConflict::OtherSource { .. } => ForeignConflictKind::OtherSource,
                        NameConflict::UserAndProject { .. } => ForeignConflictKind::UserAndProject,
                        NameConflict::BuiltinCommand => ForeignConflictKind::BuiltinCommand,
                    };
                    if !conflicts.contains(&kind) {
                        conflicts.push(kind);
                    }
                }
                let install_scope = self.resolve_scope(entry.scope).ok().map(|scope| scope.install_scope());
                let missing_env = self.missing_env.get(&entry.identity).map_or(&[][..], Vec::as_slice);
                ForeignRowProjection {
                    entry,
                    state,
                    selected: self.selected.contains(&entry.identity),
                    disabled_in_source,
                    allowed_tools,
                    conflicts,
                    missing_env,
                    unmapped_fields,
                    failure: self.failures.get(&entry.identity).copied(),
                    install_scope,
                }
            })
            .collect()
    }

    fn resolve_scope(&self, scope: ForeignScope) -> Result<ForeignTargetScope, ForeignFailure> {
        match scope {
            ForeignScope::User => Ok(ForeignTargetScope::User),
            ForeignScope::Project => match &self.project {
                Some((project, path)) => {
                    Ok(ForeignTargetScope::Project { project: project.clone(), path: path.clone() })
                }
                None => Err(ForeignFailure::ProjectClosed),
            },
        }
    }

    /// Toggles selection of the entry at `index`; ignored unless [`ForeignImportPhase::Ready`] or if not importable.
    pub fn toggle(&mut self, index: usize) {
        if self.phase != ForeignImportPhase::Ready {
            return;
        }
        let Some(entry) = self.report.as_ref().and_then(|report| report.entries.get(index)) else { return };
        if !can_import_entry(entry) {
            return;
        }
        if !self.selected.remove(&entry.identity) {
            self.selected.insert(entry.identity.clone());
        }
    }

    /// What the user is asked about before the entry at `index`, which brings code of its own, is installed. `None` for any
    /// other: those are chosen for the batch.
    pub fn wanted(&self, index: usize) -> Option<Wanted> {
        let entry = self.report.as_ref().filter(|_| self.phase == ForeignImportPhase::Ready)?.entries.get(index)?;
        let EntryOutcome::Importable(item) = &entry.outcome else { return None };
        let folder = item.folder.clone().filter(|_| item.runs_code() && entry.existing != ExistingMatch::Unchanged)?;
        Some(Wanted::Kept { folder, id: entry.identity.package_id_str().to_owned(), name: entry.name.clone() })
    }

    /// Starts an import batch over every selected, importable entry, returning the first item and
    /// the runner for any remaining items. Only allowed in [`ForeignImportPhase::Ready`]; a second
    /// press while importing or while a rescan is loading returns `None`.
    pub fn take_batch(&mut self) -> Option<(ForeignBatchItem, ForeignBatchRunner)> {
        if self.phase != ForeignImportPhase::Ready {
            return None;
        }
        let report = self.report.as_ref()?;
        let mut remaining = VecDeque::new();
        for entry in &report.entries {
            if !can_import_entry(entry) || !self.selected.contains(&entry.identity) {
                continue;
            }
            let EntryOutcome::Importable(item) = &entry.outcome else { continue };
            let install_name =
                self.install_names.get(&entry.identity).cloned().unwrap_or_else(|| entry.install_name.clone());
            let plugin = plugin_for_install(entry, &install_name).ok_or(ForeignFailure::InvalidDefinition);
            let target_scope = self.resolve_scope(entry.scope);
            let removal_stamp = match (entry.identity.package_id(), &target_scope) {
                (Some(id), Ok(scope)) => self.removals.stamp(&PackageKey { id, scope: scope.install_scope() }),
                _ => RemovalStamp::default(),
            };
            remaining.push_back(ForeignBatchItem {
                identity: entry.identity.clone(),
                scope: entry.scope,
                target_scope,
                install_name,
                plugin,
                extracted: item.secrets.clone(),
                enabled_in_source: !item.disabled_in_source,
                tool_filter: item.tool_filter.clone(),
                content_fingerprint: item.content_fingerprint,
                removal_stamp,
                folder: item.folder.clone(),
            });
        }
        let first = remaining.pop_front()?;
        self.failures.clear();
        self.phase = ForeignImportPhase::Importing;
        Some((
            first,
            ForeignBatchRunner { remaining, imported: 0, succeeded: BTreeSet::new(), failures: BTreeMap::new() },
        ))
    }

    /// Settles a finished batch, immediately removing succeeded entries from the selection so they
    /// cannot be re-taken before a rescan settles, and decides whether the dialog closes or rescans.
    pub fn finish_batch(&mut self, completion: ForeignBatchCompletion) -> ForeignBatchSettlement {
        self.selected.retain(|id| {
            !completion.succeeded.contains(id) && completion.failures.get(id) != Some(&ForeignFailure::Removed)
        });
        self.failures = completion.failures;
        match completion.outcome {
            ForeignBatchOutcome::AllSucceeded { .. } => {
                self.phase = ForeignImportPhase::Ready;
                ForeignBatchSettlement { outcome: completion.outcome, close_dialog: true, rescan: None }
            }
            ForeignBatchOutcome::Partial { .. } | ForeignBatchOutcome::AllFailed { .. } => {
                self.phase = ForeignImportPhase::Loading;
                let rescan = Some(self.allocate_scan());
                ForeignBatchSettlement { outcome: completion.outcome, close_dialog: false, rescan }
            }
        }
    }

    /// Aborts an in-flight batch (for example when the queue refuses the job, after an account
    /// switch, or after a lost task) back to Ready.
    pub fn abort_batch(&mut self) {
        if self.phase == ForeignImportPhase::Importing {
            self.phase = ForeignImportPhase::Ready;
        }
    }
}

/// Read-only filesystem and environment queries supplied by the host for [`scan_places`].
pub trait ForeignScanSource {
    /// Reads one file up to `max_bytes`, returning `(canonical_path, content)`; `None` when there is none.
    fn read_file(&self, path: &Path, max_bytes: usize) -> Option<(PathBuf, FileContent)>;
    /// Lists every file under `dir` up to `max_depth` levels matching `extension`, returning
    /// `(canonical_path, relative_path, content)`. `dir`, and a folder below it, that could not be listed is one
    /// [`FileContent::Unread`].
    fn read_dir(
        &self,
        dir: &Path,
        extension: &str,
        max_depth: usize,
        max_bytes: usize,
    ) -> Vec<(PathBuf, String, FileContent)>;
    /// The folders that lie directly in `dir`, links to one among them; none where there is no such folder.
    fn folders(&self, dir: &Path) -> Result<Vec<InnerFolder>, Unread>;
    /// Where the folder `path` really is; `None` when none is there.
    fn real_folder(&self, path: &Path) -> Option<PathBuf>;
    /// Everything in the folder of a skill, within the limits of one that is imported by its path.
    fn read_skill(&self, folder: &Path) -> Result<LocalFile, UnimportableReason>;
    /// Whether environment variable `name` is currently set to a non-empty value.
    fn has_var(&self, name: &str) -> bool;
}

/// Complete domain scan result: settled [`ScanReport`] plus unset `${NAME}` variables per entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedPlaces {
    pub report: ScanReport,
    pub missing_env: BTreeMap<ForeignIdentity, Vec<String>>,
}

/// Walks every place named by [`crate::foreign::places`], resolves any Codex `config_file` agent
/// references, calls [`crate::foreign::scan`], and computes unset `${NAME}` warnings per entry. The plugins are read by
/// `ports`, as one from a folder is.
pub fn scan_places(
    source: &dyn ForeignScanSource,
    ports: &dyn SourcePorts,
    home: Option<&Path>,
    project_dir: Option<&Path>,
    open_project: Option<String>,
    existing: Vec<ExistingEntry>,
) -> ScannedPlaces {
    let mut files = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut codex_refs: Vec<(PlaceId, PathBuf, PathBuf, usize, String)> = Vec::new();
    let root_of = |root: PlaceRoot| match root {
        PlaceRoot::Home => home,
        PlaceRoot::Project => project_dir,
    };
    let folders = InFolders::found(source, ports, &root_of);

    for spec in places(project_dir.is_some()) {
        let Some(root) = root_of(spec.root) else { continue };
        let target = root.join(spec.relative_path);
        match spec.layout {
            // [`InFolders`] has them.
            PlaceLayout::Skills | PlaceLayout::Plugins => {}
            PlaceLayout::SingleFile => {
                let Some((real, content)) = source.read_file(&target, spec.max_bytes) else { continue };
                seen_paths.insert(real);
                if matches!(spec.id, PlaceId::CodexUserConfig | PlaceId::CodexProjectConfig)
                    && let FileContent::Bytes(bytes) = &content
                {
                    let agent_place = if spec.id == PlaceId::CodexUserConfig {
                        PlaceId::CodexUserAgents
                    } else {
                        PlaceId::CodexProjectAgents
                    };
                    let config_dir = target.parent().unwrap_or(root).to_path_buf();
                    let agent_limit = agent_place.spec().max_bytes;
                    for referenced in codex_referenced_agent_files(bytes) {
                        codex_refs.push((agent_place, config_dir.clone(), root.to_path_buf(), agent_limit, referenced));
                    }
                }
                files.push(SourceFile {
                    place: spec.id,
                    relative_path: String::new(),
                    path: target.to_string_lossy().into_owned(),
                    content,
                });
            }
            PlaceLayout::Directory { extension, max_depth } => {
                for (real, relative_path, content) in source.read_dir(&target, extension, max_depth, spec.max_bytes) {
                    if folders.has(&real) {
                        continue;
                    }
                    let path = real.to_string_lossy().into_owned();
                    seen_paths.insert(real);
                    files.push(SourceFile { place: spec.id, relative_path, path, content });
                }
            }
        }
    }

    for (agent_place, config_dir, base_root, limit, raw_ref) in codex_refs {
        let Some((resolved, real, content)) = resolve_codex_ref(source, &raw_ref, &config_dir, &base_root, home, limit)
        else {
            continue;
        };
        if !seen_paths.insert(real) {
            continue;
        }
        files.push(SourceFile {
            place: agent_place,
            relative_path: raw_ref,
            path: resolved.to_string_lossy().into_owned(),
            content,
        });
    }

    let report = scan_beside(&ScanInput { open_project, files, existing }, folders.entries);
    let mut missing_env = BTreeMap::new();
    for entry in &report.entries {
        if let EntryOutcome::Importable(item) = &entry.outcome {
            let unset = item.missing_env_vars(|name| source.has_var(name));
            if !unset.is_empty() {
                missing_env.insert(entry.identity.clone(), unset);
            }
        }
    }
    ScannedPlaces { report, missing_env }
}

fn resolve_codex_ref(
    source: &dyn ForeignScanSource,
    raw: &str,
    config_dir: &Path,
    base_root: &Path,
    home: Option<&Path>,
    limit: usize,
) -> Option<(PathBuf, PathBuf, FileContent)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let path = home?.join(rest);
        let (real, content) = source.read_file(&path, limit)?;
        return Some((path, real, content));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        let (real, content) = source.read_file(path, limit)?;
        return Some((path.to_path_buf(), real, content));
    }
    let in_codex = config_dir.join(path);
    if let Some((real, content)) = source.read_file(&in_codex, limit) {
        return Some((in_codex, real, content));
    }
    let in_root = base_root.join(path);
    let (real, content) = source.read_file(&in_root, limit)?;
    Some((in_root, real, content))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::foreign::{FileContent, PlaceId, ScanInput, SourceFile, scan};
    use crate::secrets::{PackageCredential, PackageSecrets, SecretNeed, SecretOutcome};

    fn mcp_source(place: PlaceId, path: &str, body: &str) -> SourceFile {
        SourceFile {
            place,
            relative_path: String::new(),
            path: path.to_owned(),
            content: FileContent::Bytes(body.as_bytes().to_vec()),
        }
    }

    fn cmd_source(place: PlaceId, rel: &str, body: &str) -> SourceFile {
        SourceFile {
            place,
            relative_path: rel.to_owned(),
            path: format!("/home/u/{rel}"),
            content: FileContent::Bytes(body.as_bytes().to_vec()),
        }
    }

    #[test]
    fn assign_install_names_keeps_own_name_and_disambiguates_conflicts_and_builtins() {
        let claude_mcp = mcp_source(
            PlaceId::ClaudeProjectMcp,
            "/proj/.mcp.json",
            r#"{"mcpServers":{"docs":{"command":"npx","args":["-y","@a/docs"]}}}"#,
        );
        let codex_mcp = mcp_source(
            PlaceId::CodexUserConfig,
            "/home/u/.codex/config.toml",
            "[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"-y\", \"@b/docs\"]\n",
        );
        let init_cmd = cmd_source(PlaceId::ClaudeUserCommands, "init.md", "# Init\nRun setup");
        let existing = vec![ExistingEntry {
            kind: ForeignKind::McpServer,
            name: String::from("docs"),
            scope: ForeignScope::User,
            package_id: Some(PackageId::new("acme:docs").unwrap()),
            fingerprint: None,
        }];
        let report = scan(&ScanInput {
            open_project: Some(String::from("/proj")),
            files: vec![claude_mcp, codex_mcp, init_cmd],
            existing: existing.clone(),
        });
        let names = assign_install_names(&report.entries, &existing);
        let by_tool_kind = |tool: ForeignTool, kind: ForeignKind| -> String {
            let entry = report.entries.iter().find(|e| e.tool == tool && e.kind == kind).unwrap();
            names[&entry.identity].clone()
        };
        assert_eq!(by_tool_kind(ForeignTool::ClaudeCode, ForeignKind::McpServer), "docs-project");
        assert_eq!(by_tool_kind(ForeignTool::Codex, ForeignKind::McpServer), "docs-codex");
        assert_eq!(by_tool_kind(ForeignTool::ClaudeCode, ForeignKind::Command), "init-claude");

        // Re-scanning after the Claude MCP was imported keeps its previously installed name.
        let claude_entry = report
            .entries
            .iter()
            .find(|e| e.tool == ForeignTool::ClaudeCode && e.kind == ForeignKind::McpServer)
            .unwrap();
        let mut after_install = existing;
        after_install.push(ExistingEntry {
            kind: ForeignKind::McpServer,
            name: String::from("docs-project"),
            scope: ForeignScope::Project,
            package_id: claude_entry.identity.package_id(),
            fingerprint: None,
        });
        let names_again = assign_install_names(&report.entries, &after_install);
        assert_eq!(names_again[&claude_entry.identity], "docs-project");
    }

    #[test]
    fn project_existing_entries_and_idempotent_decision_detect_unchanged_and_changed_secrets() {
        let key = PackageKey { id: PackageId::new("local:0123456789abcdef").unwrap(), scope: InstallScope::Global };
        let manifest_digest = Sha256Digest::hash_bytes(b"manifest-v1");
        let mut secrets = PackageSecrets::default();
        let refs = BTreeMap::from([(String::from("token"), String::from("{file:/store/p/tx1/token}"))]);
        secrets.follow([crate::secrets::CommittedSecrets { key: key.clone(), is_on: true, refs: &refs }]);
        let need = SecretNeed {
            key: key.clone(),
            entry: String::from("token"),
            reference: String::from("{file:/store/p/tx1/token}"),
        };
        let cred = PackageCredential {
            path: String::from("/store/p/tx1/token"),
            package: String::from("p"),
            value: Redacted::new(String::from("FAKE-live-secret")),
        };
        secrets.settle(SecretOutcome { opened: vec![(need, cred)], ..Default::default() });

        let components = [(LedgerEntryKind::Mcp, String::from("notes"))];
        let projected = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            name: "",
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            committed_need_refs: &refs,
            held_credentials: secrets.of(&key),
            stored_fingerprint_hex: None,
            stored_tool_filter: StoredToolFilter::Absent,
            is_published: true,
        }]);
        let expected_fp = content_fingerprint_of(
            manifest_digest,
            &[("token", secret_digest(&Redacted::new(String::from("FAKE-live-secret"))))],
        );
        let kinds: Vec<_> = projected.iter().map(|entry| entry.kind).collect();
        assert_eq!(kinds, [ForeignKind::McpServer, ForeignKind::Plugin], "the part, and the package as a whole");
        assert_eq!(projected[0].fingerprint, Some(expected_fp));
        let without = projected[1].fingerprint.unwrap();
        assert_eq!(
            decide_foreign_install(&projected, ForeignScope::User, &key.id, without, false),
            ForeignInstallDecision::Commit,
            "the part without its key is not what is there"
        );
        assert_eq!(
            decide_foreign_install(&projected, ForeignScope::User, &key.id, expected_fp, false),
            ForeignInstallDecision::AlreadyCommitted
        );
        let rotated_fp = content_fingerprint_of(
            manifest_digest,
            &[("token", secret_digest(&Redacted::new(String::from("FAKE-new-secret"))))],
        );
        assert_eq!(
            decide_foreign_install(&projected, ForeignScope::User, &key.id, rotated_fp, false),
            ForeignInstallDecision::Commit
        );
        assert_eq!(
            decide_foreign_install(&projected, ForeignScope::User, &key.id, rotated_fp, true),
            ForeignInstallDecision::RemovedSinceAsked
        );
        assert_eq!(
            decide_foreign_install(&projected, ForeignScope::User, &key.id, expected_fp, true),
            ForeignInstallDecision::AlreadyCommitted
        );

        // When the package is off (no opened secret) but refs are still intact, projection falls back to the stored option hex.
        let empty = PackageSecrets::default();
        let fallback_hex = expected_fp.to_hex();
        let projected_off = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            name: "",
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            committed_need_refs: &refs,
            held_credentials: empty.of(&key),
            stored_fingerprint_hex: Some(&fallback_hex),
            stored_tool_filter: StoredToolFilter::Absent,
            is_published: true,
        }]);
        assert_eq!(projected_off[0].fingerprint, Some(expected_fp));

        // When credentials were cleared (`committed_need_refs` is empty), fallback is NOT used so re-import is allowed.
        let cleared_refs = BTreeMap::new();
        let projected_cleared = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            name: "",
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            committed_need_refs: &cleared_refs,
            held_credentials: empty.of(&key),
            stored_fingerprint_hex: Some(&fallback_hex),
            stored_tool_filter: StoredToolFilter::Absent,
            is_published: true,
        }]);
        assert_eq!(projected_cleared[0].fingerprint, None);
    }

    #[test]
    fn prepare_foreign_secrets_enforces_limit_and_valid_entry_names() {
        let ok_secret = ExtractedSecret {
            need_id: String::from("API_KEY"),
            label: String::from("API Key"),
            value: crate::foreign::SecretValue::new(Redacted::new("k".repeat(MAX_SECRET_BYTES))),
        };
        assert_eq!(prepare_foreign_secrets(&[ok_secret]).unwrap().len(), 1);

        let too_large = ExtractedSecret {
            need_id: String::from("API_KEY"),
            label: String::from("API Key"),
            value: crate::foreign::SecretValue::new(Redacted::new("k".repeat(MAX_SECRET_BYTES + 1))),
        };
        assert_eq!(prepare_foreign_secrets(&[too_large]), Err(SettingRefusal::Invalid(String::from("API Key"))));

        let blank_id = ExtractedSecret {
            need_id: String::from("  "),
            label: String::from("Blank"),
            value: crate::foreign::SecretValue::new(Redacted::new(String::from("val"))),
        };
        assert_eq!(prepare_foreign_secrets(&[blank_id]), Err(SettingRefusal::Invalid(String::from("Blank"))));
    }

    #[test]
    fn batch_continues_after_one_failure_blocks_double_press_and_reselects_only_failed_for_retry() {
        let file = mcp_source(
            PlaceId::ClaudeProjectMcp,
            "/proj/.mcp.json",
            r#"{"mcpServers":{"alpha":{"command":"npx","args":["-y","@a/alpha"]},"beta":{"command":"npx","args":["-y","@a/beta"]}}}"#,
        );
        let report_1 = scan(&ScanInput {
            open_project: Some(String::from("/proj")),
            files: vec![file.clone()],
            existing: Vec::new(),
        });
        assert_eq!(report_1.entries.len(), 2);

        let mut session = ForeignImportSession::default();
        let proj = (ProjectId::new("proj").unwrap(), CanonicalDirectory::new("/proj").unwrap());
        let scan_1 = session.begin_scan().unwrap();
        assert!(session.apply_scan(
            scan_1,
            Some(proj.clone()),
            ScannedPlaces { report: report_1.clone(), missing_env: BTreeMap::new() },
            RemovalTracker::default(),
            false,
        ));
        assert_eq!(session.selected().len(), 2);

        let (first, runner) = session.take_batch().expect("first press starts batch");
        assert_eq!(session.phase(), ForeignImportPhase::Importing);
        assert!(session.take_batch().is_none(), "second press while importing is a no-op");
        assert!(session.begin_scan().is_none(), "scan cannot interrupt an active batch");

        // First entry fails, second entry still runs and succeeds.
        assert_eq!(
            first.target_scope,
            Ok(ForeignTargetScope::Project { project: proj.0.clone(), path: proj.1.clone() })
        );
        let ForeignBatchProgress::Continue { next: second, runner } =
            runner.record_step(first.identity.clone(), Err(ForeignFailure::KeyStoreUnavailable))
        else {
            panic!("expected second item after first failed");
        };
        let ForeignBatchProgress::Finished(completion) = runner.record_step(second.identity.clone(), Ok(true)) else {
            panic!("expected finished batch");
        };
        assert_eq!(completion.outcome, ForeignBatchOutcome::Partial { imported: 1, failed: 1 });
        let settled = session.finish_batch(completion);
        let rescan = settled.rescan.expect("partial failure allocates a rescan token");
        assert!(!settled.close_dialog);
        assert_eq!(session.phase(), ForeignImportPhase::Loading);

        // Rescan sees second entry already committed (Unchanged) and first entry still New.
        let second_accepted = second.plugin.unwrap().accept().unwrap();
        let second_key = PackageKey {
            id: second_accepted.definition.id.clone(),
            scope: InstallScope::Project { project_id: codepuppy_contracts::entities::ProjectId::new("proj").unwrap() },
        };
        let empty_refs = BTreeMap::new();
        let empty_secrets = PackageSecrets::default();
        let existing_after = project_existing_entries(&[CommittedForeignPackage {
            key: &second_key,
            name: "",
            manifest_digest: second_accepted.definition.digest,
            components: &[(LedgerEntryKind::Mcp, second.install_name.clone())],
            declared_need_ids: &[],
            committed_need_refs: &empty_refs,
            held_credentials: empty_secrets.of(&second_key),
            stored_fingerprint_hex: None,
            stored_tool_filter: StoredToolFilter::Absent,
            is_published: true,
        }]);
        let report_2 = scan(&ScanInput {
            open_project: Some(String::from("/proj")),
            files: vec![file],
            existing: existing_after.clone(),
        });
        assert!(session.apply_scan(
            rescan,
            Some(proj),
            ScannedPlaces { report: report_2, missing_env: BTreeMap::new() },
            RemovalTracker::default(),
            true,
        ));
        assert_eq!(session.phase(), ForeignImportPhase::Ready);
        assert_eq!(session.selected().len(), 1);
        assert!(session.selected().contains(&first.identity), "only the failed entry is selected for the second press");

        let (retried, retry_runner) = session.take_batch().expect("second press retries only the failed entry");
        assert_eq!(retried.identity, first.identity);
        assert!(matches!(
            retry_runner.record_step(retried.identity, Ok(true)),
            ForeignBatchProgress::Finished(ForeignBatchCompletion {
                outcome: ForeignBatchOutcome::AllSucceeded { imported: 1 },
                ..
            })
        ));
    }

    #[test]
    fn unreadable_secret_is_not_masked_by_stored_fingerprint() {
        let key = PackageKey { id: PackageId::new("local:0123456789abcdef").unwrap(), scope: InstallScope::Global };
        let manifest_digest = Sha256Digest::hash_bytes(b"manifest-v1");
        let mut secrets = PackageSecrets::default();
        let refs = BTreeMap::from([(String::from("token"), String::from("{file:/store/p/tx1/token}"))]);
        secrets.follow([crate::secrets::CommittedSecrets { key: key.clone(), is_on: true, refs: &refs }]);
        let need = SecretNeed {
            key: key.clone(),
            entry: String::from("token"),
            reference: String::from("{file:/store/p/tx1/token}"),
        };
        secrets.settle(SecretOutcome { unreadable: vec![need], ..Default::default() });
        let stored_fp =
            content_fingerprint_of(manifest_digest, &[("token", Sha256Digest::hash_bytes(b"old"))]).to_hex();
        let components = [(LedgerEntryKind::Mcp, String::from("notes"))];
        let projected = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            name: "",
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            committed_need_refs: &refs,
            held_credentials: secrets.of(&key),
            stored_fingerprint_hex: Some(&stored_fp),
            stored_tool_filter: StoredToolFilter::Absent,
            is_published: true,
        }]);
        assert_eq!(projected[0].fingerprint, None, "unreadable secret must not be treated as still present");
    }

    #[test]
    fn finish_batch_drops_succeeded_and_loading_blocks_take_batch() {
        let proj = (ProjectId::new("proj").unwrap(), CanonicalDirectory::new("/proj").unwrap());
        let file = mcp_source(
            PlaceId::ClaudeProjectMcp,
            "/proj/.mcp.json",
            r#"{"mcpServers":{"alpha":{"command":"npx","args":["-y","@a/alpha"]},"beta":{"command":"npx","args":["-y","@a/beta"]}}}"#,
        );
        let report =
            scan(&ScanInput { open_project: Some(String::from("/proj")), files: vec![file], existing: Vec::new() });

        // Without an open project, a project-scoped entry reports ProjectClosed.
        let mut closed_session = ForeignImportSession::default();
        let closed_scan = closed_session.begin_scan().unwrap();
        assert!(closed_session.apply_scan(
            closed_scan,
            None,
            ScannedPlaces { report: report.clone(), missing_env: BTreeMap::new() },
            RemovalTracker::default(),
            false,
        ));
        assert_eq!(closed_session.take_batch().unwrap().0.target_scope, Err(ForeignFailure::ProjectClosed));

        // With an open project, WriteFailed on the first item still lets the second commit cleanly.
        let mut session = ForeignImportSession::default();
        let scan = session.begin_scan().unwrap();
        assert!(session.apply_scan(
            scan,
            Some(proj.clone()),
            ScannedPlaces { report, missing_env: BTreeMap::new() },
            RemovalTracker::default(),
            false,
        ));
        let (first, runner) = session.take_batch().unwrap();
        let expected_scope = Ok(ForeignTargetScope::Project { project: proj.0, path: proj.1 });
        assert_eq!(first.target_scope, expected_scope);
        let ForeignBatchProgress::Continue { next: second, runner } =
            runner.record_step(first.identity.clone(), Err(ForeignFailure::WriteFailed))
        else {
            panic!("expected second item");
        };
        assert_eq!(second.target_scope, expected_scope);
        let ForeignBatchProgress::Finished(completion) = runner.record_step(second.identity.clone(), Ok(true)) else {
            panic!("expected finished batch");
        };
        assert_eq!(completion.outcome, ForeignBatchOutcome::Partial { imported: 1, failed: 1 });
        let settled = session.finish_batch(completion);
        assert!(settled.rescan.is_some() && !settled.close_dialog);
        assert_eq!(session.phase(), ForeignImportPhase::Loading);
        assert!(!session.selected().contains(&second.identity), "succeeded item must leave selection on settle");
        assert!(session.take_batch().is_none(), "must not build a batch from stale report while Loading");
    }

    #[test]
    fn apply_scan_fingerprint_matches_projected_renamed_entry() {
        let file = mcp_source(
            PlaceId::ClaudeProjectMcp,
            "/proj/.mcp.json",
            r#"{"mcpServers":{"docs":{"command":"npx","args":["-y","@a/docs"]}}}"#,
        );
        let existing = vec![ExistingEntry {
            kind: ForeignKind::McpServer,
            name: String::from("docs"),
            scope: ForeignScope::User,
            package_id: Some(PackageId::new("acme:docs").unwrap()),
            fingerprint: None,
        }];
        let report = scan(&ScanInput { open_project: Some(String::from("/proj")), files: vec![file], existing });
        let mut session = ForeignImportSession::default();
        let scan = session.begin_scan().unwrap();
        assert!(session.apply_scan(
            scan,
            None,
            ScannedPlaces { report, missing_env: BTreeMap::new() },
            RemovalTracker::default(),
            false,
        ));
        let (item, _) = session.take_batch().unwrap();
        assert_eq!(item.install_name, "docs-project");
        let accepted = item.plugin.unwrap().accept().unwrap();
        let key = PackageKey {
            id: accepted.definition.id.clone(),
            scope: InstallScope::Project { project_id: codepuppy_contracts::entities::ProjectId::new("proj").unwrap() },
        };
        let empty_refs = BTreeMap::new();
        let projected = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            name: "",
            manifest_digest: accepted.definition.digest,
            components: &[(LedgerEntryKind::Mcp, item.install_name.clone())],
            declared_need_ids: &[],
            committed_need_refs: &empty_refs,
            held_credentials: PackageSecrets::default().of(&key),
            stored_fingerprint_hex: None,
            stored_tool_filter: StoredToolFilter::Absent,
            is_published: true,
        }]);
        assert_eq!(
            decide_foreign_install(
                &projected,
                ForeignScope::Project,
                &accepted.definition.id,
                item.content_fingerprint,
                false,
            ),
            ForeignInstallDecision::AlreadyCommitted
        );
    }

    #[test]
    fn finish_batch_closes_dialog_only_on_all_succeeded_and_rows_project_deduped_conflicts_and_scope() {
        let proj = (ProjectId::new("proj").unwrap(), CanonicalDirectory::new("/proj").unwrap());
        let f1 = mcp_source(
            PlaceId::ClaudeProjectMcp,
            "/proj/.mcp.json",
            r#"{"mcpServers":{"dup":{"command":"npx","args":["-y","@a/dup"]}}}"#,
        );
        let f2 = mcp_source(
            PlaceId::CodexProjectConfig,
            "/proj/.codex/config.toml",
            "[mcp_servers.dup]\ncommand = \"npx\"\nargs = [\"-y\", \"@b/dup\"]\n",
        );
        let f3 = mcp_source(
            PlaceId::ClaudeUserConfig,
            "/home/u/.claude.json",
            r#"{"mcpServers":{"dup":{"command":"npx","args":["-y","@c/dup"]}}}"#,
        );
        let base_existing = vec![
            ExistingEntry {
                kind: ForeignKind::McpServer,
                name: String::from("dup"),
                scope: ForeignScope::User,
                package_id: Some(PackageId::new("acme:dup-1").unwrap()),
                fingerprint: None,
            },
            ExistingEntry {
                kind: ForeignKind::McpServer,
                name: String::from("dup"),
                scope: ForeignScope::Project,
                package_id: Some(PackageId::new("acme:dup-2").unwrap()),
                fingerprint: None,
            },
        ];
        // Pre-scan once to capture settled identities/fingerprints so f2 projects Imported and f3 projects Changed.
        let initial = scan(&ScanInput {
            open_project: Some(String::from("/proj")),
            files: vec![f1.clone(), f2.clone(), f3.clone()],
            existing: base_existing.clone(),
        });
        let f2_entry = initial.entries.iter().find(|e| e.tool == ForeignTool::Codex).unwrap();
        let f3_entry = initial.entries.iter().find(|e| e.scope == ForeignScope::User).unwrap();
        let EntryOutcome::Importable(f2_item) = &f2_entry.outcome else { panic!("expected importable f2") };
        let mut existing = base_existing;
        existing.push(ExistingEntry {
            kind: ForeignKind::McpServer,
            name: f2_entry.install_name.clone(),
            scope: ForeignScope::Project,
            package_id: f2_entry.identity.package_id(),
            fingerprint: Some(f2_item.content_fingerprint),
        });
        existing.push(ExistingEntry {
            kind: ForeignKind::McpServer,
            name: f3_entry.install_name.clone(),
            scope: ForeignScope::User,
            package_id: f3_entry.identity.package_id(),
            fingerprint: Some(Sha256Digest::hash_bytes(b"older-fingerprint")),
        });

        let report = scan(&ScanInput {
            open_project: Some(String::from("/proj")),
            files: vec![f1, f2, f3],
            existing: existing.clone(),
        });
        let proj_entry_id = report
            .entries
            .iter()
            .find(|e| e.tool == ForeignTool::ClaudeCode && e.scope == ForeignScope::Project)
            .unwrap()
            .identity
            .clone();
        let codex_entry_id = report.entries.iter().find(|e| e.tool == ForeignTool::Codex).unwrap().identity.clone();
        let user_entry_id = report.entries.iter().find(|e| e.scope == ForeignScope::User).unwrap().identity.clone();

        let mut session = ForeignImportSession::default();
        let scan = session.begin_scan().unwrap();
        assert!(session.apply_scan(
            scan,
            Some(proj.clone()),
            ScannedPlaces {
                report,
                missing_env: BTreeMap::from([(proj_entry_id.clone(), vec![String::from("API_KEY")])]),
            },
            RemovalTracker::default(),
            false,
        ));
        let rows = session.rows();
        assert_eq!(rows.len(), 3);
        let proj_row = rows.iter().find(|r| r.entry.identity == proj_entry_id).unwrap();
        let codex_row = rows.iter().find(|r| r.entry.identity == codex_entry_id).unwrap();
        let user_row = rows.iter().find(|r| r.entry.identity == user_entry_id).unwrap();
        assert_eq!(proj_row.state, ForeignRowState::New);
        assert!(proj_row.selected);
        assert_eq!(codex_row.state, ForeignRowState::Imported);
        assert!(!codex_row.selected);
        assert_eq!(user_row.state, ForeignRowState::Changed);
        assert!(user_row.selected);
        assert_eq!(proj_row.install_scope, Some(InstallScope::Project { project_id: proj.0 }));
        assert_eq!(proj_row.missing_env, &["API_KEY"]);
        assert_eq!(user_row.install_scope, Some(InstallScope::Global));
        assert_eq!(
            proj_row.conflicts.iter().filter(|c| **c == ForeignConflictKind::AlreadyInstalled).count(),
            1,
            "duplicate conflict kinds must be deduplicated once in the domain"
        );
        assert!(proj_row.conflicts.contains(&ForeignConflictKind::OtherSource));
        assert!(proj_row.conflicts.contains(&ForeignConflictKind::UserAndProject));

        // Drive the real batch through take_batch -> record_step -> finish_batch.
        let (mut current, mut runner) = session.take_batch().expect("two selectable entries start a batch");
        assert_eq!(session.phase(), ForeignImportPhase::Importing);
        let completion = loop {
            match runner.record_step(current.identity, Ok(true)) {
                ForeignBatchProgress::Continue { next, runner: next_runner } => {
                    current = *next;
                    runner = next_runner;
                }
                ForeignBatchProgress::Finished(done) => break done,
            }
        };
        assert_eq!(completion.outcome, ForeignBatchOutcome::AllSucceeded { imported: 2 });
        let settled = session.finish_batch(completion);
        assert!(settled.close_dialog && settled.rescan.is_none());
        assert_eq!(session.phase(), ForeignImportPhase::Ready);
        assert!(session.selected().is_empty(), "all succeeded entries must leave selection");
    }

    #[test]
    fn plan_foreign_install_config_preserves_disabled_state_tracks_filter_clear_and_classifies_errors() {
        let fp = Sha256Digest::hash_bytes(b"fp");
        let secret = ExtractedSecret {
            need_id: String::from("TOKEN"),
            label: String::from("Token"),
            value: crate::foreign::SecretValue::new(Redacted::new(String::from("FAKE-val"))),
        };
        let filter = SourceToolFilter { enabled_tools: Some(vec![String::from("read")]), disabled_tools: Vec::new() };
        let plan =
            plan_foreign_install_config(Some(false), true, &StoredToolFilter::Absent, &[secret], &filter, fp).unwrap();
        assert!(!plan.enabled, "updating a user-disabled package must preserve disabled state");
        assert_eq!(plan.options.get(FOREIGN_FINGERPRINT_OPTION), Some(&json!(fp.to_hex()).to_string()));
        assert_eq!(
            plan.options.get(FOREIGN_TOOL_FILTER_OPTION),
            Some(&json!("{\"enabled_tools\":[\"read\"]}").to_string())
        );
        assert_eq!(plan.secrets.len(), 1);

        let cleared_valid = plan_foreign_install_config(
            None,
            true,
            &StoredToolFilter::Valid(filter.clone()),
            &[],
            &SourceToolFilter::default(),
            fp,
        )
        .unwrap();
        assert!(cleared_valid.enabled);
        assert!(!cleared_valid.options.contains_key(FOREIGN_FINGERPRINT_OPTION));
        assert_eq!(cleared_valid.options.get(FOREIGN_TOOL_FILTER_OPTION), Some(&json!("").to_string()));

        // First install of an entry switched off in its source starts disabled.
        let source_enabled = false;
        let disabled_first = plan_foreign_install_config(
            None,
            source_enabled,
            &StoredToolFilter::Absent,
            &[],
            &SourceToolFilter::default(),
            fp,
        )
        .unwrap();
        assert_eq!(disabled_first.enabled, source_enabled, "first install of a source-disabled entry starts disabled");

        // A damaged stored filter is NOT treated as absent: re-importing without limits clears it,
        // and re-importing with limits replaces it in the same transaction.
        let cleared_damaged = plan_foreign_install_config(
            Some(true),
            true,
            &StoredToolFilter::Damaged,
            &[],
            &SourceToolFilter::default(),
            fp,
        )
        .unwrap();
        assert_eq!(cleared_damaged.options.get(FOREIGN_TOOL_FILTER_OPTION), Some(&json!("").to_string()));
        let replaced_damaged =
            plan_foreign_install_config(Some(true), true, &StoredToolFilter::Damaged, &[], &filter, fp).unwrap();
        assert_eq!(
            replaced_damaged.options.get(FOREIGN_TOOL_FILTER_OPTION),
            Some(&json!("{\"enabled_tools\":[\"read\"]}").to_string())
        );

        // Damaged stored filter never produces a committed fingerprint, so re-import always commits.
        let key = PackageKey { id: PackageId::new("local:0123456789abcdef").unwrap(), scope: InstallScope::Global };
        let empty_refs = BTreeMap::new();
        let damaged_projected = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            name: "",
            manifest_digest: fp,
            components: &[(LedgerEntryKind::Mcp, String::from("scoped"))],
            declared_need_ids: &[],
            committed_need_refs: &empty_refs,
            held_credentials: PackageSecrets::default().of(&key),
            stored_fingerprint_hex: Some(&fp.to_hex()),
            stored_tool_filter: StoredToolFilter::Damaged,
            is_published: true,
        }]);
        assert_eq!(damaged_projected[0].fingerprint, None);

        assert_eq!(
            ForeignFailure::from_install_error(ForeignInstallErrorKind::Storage(StorageFailure::KeyStoreUnavailable)),
            ForeignFailure::KeyStoreUnavailable
        );
        assert_eq!(
            ForeignFailure::from_install_error(ForeignInstallErrorKind::SettingRefusal),
            ForeignFailure::SecretTooLarge
        );
        assert_eq!(
            ForeignFailure::from_install_error(ForeignInstallErrorKind::ComponentConflict),
            ForeignFailure::ComponentConflict
        );
        assert_eq!(
            ForeignFailure::from_install_error(ForeignInstallErrorKind::InvalidDefinition),
            ForeignFailure::InvalidDefinition
        );
        assert_eq!(ForeignFailure::from_install_error(ForeignInstallErrorKind::Other), ForeignFailure::WriteFailed);
    }

    #[test]
    fn removed_entry_in_batch_records_stamp_refuses_reinstall_and_does_not_auto_reselect() {
        let file_a = cmd_source(PlaceId::ClaudeUserAgents, "agent_a.md", "---\nname: agent_a\n---\nA.\n");
        let file_b = cmd_source(PlaceId::ClaudeUserAgents, "agent_b.md", "---\nname: agent_b\n---\nB v2.\n");
        let report_1 =
            scan(&ScanInput { open_project: None, files: vec![file_a.clone(), file_b.clone()], existing: Vec::new() });

        let mut tracker = RemovalTracker::default();
        let mut session = ForeignImportSession::default();
        let scan_1 = session.begin_scan().unwrap();
        assert!(session.apply_scan(
            scan_1,
            None,
            ScannedPlaces { report: report_1, missing_env: BTreeMap::new() },
            tracker.clone(),
            false,
        ));
        let (first, runner) = session.take_batch().unwrap();
        let ForeignBatchProgress::Continue { next: second, runner } =
            runner.record_step(first.identity.clone(), Ok(true))
        else {
            panic!("expected second item");
        };
        let key_b = PackageKey { id: second.identity.package_id().unwrap(), scope: InstallScope::Global };
        tracker.record_removal(key_b.clone());
        assert!(tracker.removed_since(&key_b, second.removal_stamp));
        assert_eq!(
            decide_foreign_install(&[], ForeignScope::User, &key_b.id, second.content_fingerprint, true),
            ForeignInstallDecision::RemovedSinceAsked
        );

        let ForeignBatchProgress::Finished(completion) =
            runner.record_step(second.identity.clone(), Err(ForeignFailure::Removed))
        else {
            panic!("expected finished batch");
        };
        assert_eq!(completion.outcome, ForeignBatchOutcome::Partial { imported: 1, failed: 1 });
        let settled = session.finish_batch(completion);
        let rescan = settled.rescan.expect("removed item triggers rescan");
        assert!(!settled.close_dialog);
        assert!(
            !session.selected().contains(&second.identity),
            "removed entry must leave selection immediately on finish_batch"
        );

        let report_2 = scan(&ScanInput { open_project: None, files: vec![file_a, file_b], existing: Vec::new() });
        assert!(session.apply_scan(
            rescan,
            None,
            ScannedPlaces { report: report_2, missing_env: BTreeMap::new() },
            tracker,
            true,
        ));
        let row_b = session.rows().into_iter().find(|r| r.entry.identity == second.identity).unwrap();
        assert!(!row_b.selected, "removed entry must not auto-reselect after rescan");
        assert_eq!(row_b.failure, Some(ForeignFailure::Removed));
    }

    #[test]
    fn stale_scan_receipt_changes_neither_phase_nor_rows_nor_selection() {
        let old_file = cmd_source(PlaceId::ClaudeUserAgents, "old.md", "---\nname: old\n---\nOld.\n");
        let new_file = cmd_source(PlaceId::ClaudeUserAgents, "fresh.md", "---\nname: fresh\n---\nFresh.\n");
        let report_initial =
            scan(&ScanInput { open_project: None, files: vec![old_file.clone()], existing: Vec::new() });
        let report_stale = scan(&ScanInput { open_project: None, files: vec![old_file], existing: Vec::new() });
        let report_current = scan(&ScanInput { open_project: None, files: vec![new_file], existing: Vec::new() });

        let mut session = ForeignImportSession::default();
        let initial = session.begin_scan().unwrap();
        assert!(session.apply_scan(
            initial,
            None,
            ScannedPlaces { report: report_initial, missing_env: BTreeMap::new() },
            RemovalTracker::default(),
            false,
        ));
        assert_eq!(session.phase(), ForeignImportPhase::Ready);

        // Two overlapping scans: scan_1 is superseded by scan_2 before either finishes.
        let scan_1 = session.begin_scan().unwrap();
        let scan_2 = session.begin_scan().unwrap();
        assert_ne!(scan_1, scan_2);
        assert_eq!(session.phase(), ForeignImportPhase::Loading);

        // Stale cancel_scan and stale apply_scan must both be ignored completely.
        assert!(!session.cancel_scan(scan_1));
        assert_eq!(session.phase(), ForeignImportPhase::Loading);
        assert!(session.take_batch().is_none());
        assert!(!session.apply_scan(
            scan_1,
            None,
            ScannedPlaces { report: report_stale, missing_env: BTreeMap::new() },
            RemovalTracker::default(),
            false,
        ));
        assert_eq!(session.phase(), ForeignImportPhase::Loading);
        assert_eq!(session.rows()[0].entry.name, "old");

        // Only the active scan ends Loading and updates rows.
        assert!(session.apply_scan(
            scan_2,
            None,
            ScannedPlaces { report: report_current, missing_env: BTreeMap::new() },
            RemovalTracker::default(),
            false,
        ));
        assert_eq!(session.phase(), ForeignImportPhase::Ready);
        assert_eq!(session.rows().len(), 1);
        assert_eq!(session.rows()[0].entry.name, "fresh");
    }
}
