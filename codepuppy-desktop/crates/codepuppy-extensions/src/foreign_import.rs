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

use codepuppy_contracts::entities::{InstallScope, PackageId};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, Sha256Hasher};
use serde_json::Value;

use crate::admission::{LedgerEntryKind, canonical_json};
use crate::conversion::ConvertedPlugin;
use crate::conversion::local::package_name;
use crate::definition::is_builtin_command;
use crate::foreign::{
    EntryOutcome, ExistingEntry, ExistingMatch, ExtractedSecret, FileContent, ForeignEntry, ForeignIdentity,
    ForeignKind, ForeignScope, ForeignTool, NameConflict, PlaceId, PlaceLayout, PlaceRoot, ScanInput, ScanReport,
    SourceFile, SourceToolFilter, codex_referenced_agent_files, places, scan,
};
use crate::key::PackageKey;
use crate::secrets::{MAX_SECRET_BYTES, PackageSecretView, SecretState};
use crate::settings::SettingRefusal;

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

/// Whether `entry` is currently importable (new, changed, or same-identity — never unchanged or unimportable).
pub const fn can_import_entry(entry: &ForeignEntry) -> bool {
    matches!(entry.outcome, EntryOutcome::Importable(_)) && !matches!(entry.existing, ExistingMatch::Unchanged)
}

fn is_valid_install_name(kind: ForeignKind, name: &str, taken: &BTreeSet<(ForeignKind, String)>) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(char::is_control)
        && !(kind == ForeignKind::Command && is_builtin_command(name))
        && !taken.contains(&(kind, name.to_owned()))
}

fn sanitize_base_name(base: &str) -> String {
    let clean: String = base.chars().filter(|c| !c.is_control()).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() { String::from("entry") } else { trimmed.to_owned() }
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
        let Some((known_idx, known)) = existing
            .iter()
            .enumerate()
            .find(|(_, item)| item.package_id.as_ref().map(PackageId::as_str) == Some(entry.identity.package_id_str()))
        else {
            continue;
        };
        matched_entries.insert(entry_idx);
        matched_existing.insert(known_idx);
        if matches!(entry.outcome, EntryOutcome::Importable(_)) {
            let chosen = if is_valid_install_name(entry.kind, &known.name, &taken) {
                known.name.clone()
            } else {
                disambiguate_name(&entry.name, entry.tool, entry.scope, entry.kind, &taken)
            };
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
        let chosen = if is_valid_install_name(entry.kind, &entry.name, &taken) {
            entry.name.clone()
        } else {
            disambiguate_name(&entry.name, entry.tool, entry.scope, entry.kind, &taken)
        };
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
        if let EntryOutcome::Importable(item) = &mut entry.outcome {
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
            if known.package_id.as_ref().map(PackageId::as_str) == Some(entry.identity.package_id_str()) {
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
        if entry.kind == ForeignKind::Command && is_builtin_command(&entry.name) {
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
    pub manifest_digest: Sha256Digest,
    pub components: &'a [(LedgerEntryKind, String)],
    pub declared_need_ids: &'a [&'a str],
    /// Stored secret references currently committed in `package_secrets`.
    pub committed_need_refs: &'a BTreeMap<String, String>,
    pub held_credentials: PackageSecretView<'a>,
    pub stored_fingerprint_hex: Option<&'a str>,
    pub stored_tool_filter_json: Option<&'a str>,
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
    }
    out
}

fn committed_fingerprint(package: &CommittedForeignPackage<'_>) -> Option<Sha256Digest> {
    if !package.is_published || !package.key.id.as_str().starts_with("local:") {
        return None;
    }
    if package.declared_need_ids.is_empty() {
        return Some(content_fingerprint_of_with_filter(package.manifest_digest, &[], package.stored_tool_filter_json));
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
            Some(SecretState::ToOpen | SecretState::WaitingForKeyStore) | None => {
                any_unopened = true;
            }
        }
    }
    if !any_unopened && digests.len() == package.declared_need_ids.len() {
        return Some(content_fingerprint_of_with_filter(
            package.manifest_digest,
            &digests,
            package.stored_tool_filter_json,
        ));
    }
    package.stored_fingerprint_hex.and_then(|hex| Sha256Digest::parse_hex(hex).ok())
}

/// Whether installing a foreign entry should commit or skip as already up to date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignInstallDecision {
    /// Identical `(scope, package_id, content_fingerprint)` is already committed (second press / race).
    AlreadyCommitted,
    /// Proceed with the atomic install-with-config transaction.
    Commit,
}

/// Decides idempotently whether `package_id` with `content_fingerprint` in `scope` needs committing.
pub fn decide_foreign_install(
    existing: &[ExistingEntry],
    scope: ForeignScope,
    package_id: &PackageId,
    content_fingerprint: Sha256Digest,
) -> ForeignInstallDecision {
    let already_there = existing.iter().any(|entry| {
        entry.scope == scope
            && entry.package_id.as_ref() == Some(package_id)
            && entry.fingerprint == Some(content_fingerprint)
    });
    if already_there { ForeignInstallDecision::AlreadyCommitted } else { ForeignInstallDecision::Commit }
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
}

/// One chosen foreign entry scheduled in a batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignBatchItem {
    pub identity: ForeignIdentity,
    pub scope: ForeignScope,
    pub install_name: String,
    pub plugin: Result<ConvertedPlugin, ForeignFailure>,
    pub extracted: Vec<ExtractedSecret>,
    pub enabled_in_source: bool,
    pub tool_filter: SourceToolFilter,
    pub content_fingerprint: Sha256Digest,
}

/// Terminal summary once every item in a [`ForeignBatchRunner`] has settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignBatchOutcome {
    AllSucceeded { imported: usize },
    Partial { imported: usize, failed: usize },
    AllFailed { failed: usize },
}

/// Result of recording one entry's outcome in a [`ForeignBatchRunner`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignBatchProgress {
    /// More entries remain in the batch; continue even if the previous entry failed.
    Continue,
    /// Every entry in the batch has run.
    Finished(ForeignBatchOutcome),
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
    /// Pops the next selected entry to commit.
    pub fn next_item(&mut self) -> Option<ForeignBatchItem> {
        self.remaining.pop_front()
    }

    /// Records the outcome of `identity` (`Ok(true)` = committed, `Ok(false)` = already committed,
    /// `Err(reason)` = failed) and says whether more entries remain or the batch is finished.
    pub fn record_step(
        &mut self,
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
        if !self.remaining.is_empty() {
            return ForeignBatchProgress::Continue;
        }
        let outcome = if self.failures.is_empty() {
            ForeignBatchOutcome::AllSucceeded { imported: self.imported }
        } else if self.imported > 0 {
            ForeignBatchOutcome::Partial { imported: self.imported, failed: self.failures.len() }
        } else {
            ForeignBatchOutcome::AllFailed { failed: self.failures.len() }
        };
        ForeignBatchProgress::Finished(outcome)
    }

    pub fn succeeded(&self) -> &BTreeSet<ForeignIdentity> {
        &self.succeeded
    }

    pub fn failures(&self) -> &BTreeMap<ForeignIdentity, ForeignFailure> {
        &self.failures
    }

    pub fn into_failures(self) -> BTreeMap<ForeignIdentity, ForeignFailure> {
        self.failures
    }

    pub fn into_settlement(self) -> (BTreeSet<ForeignIdentity>, BTreeMap<ForeignIdentity, ForeignFailure>) {
        (self.succeeded, self.failures)
    }
}

/// Pure domain state machine for one window's foreign-import dialog: selection defaults, rescan
/// reconciliation, double-press suppression while importing or loading, and retrying only failed entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForeignImportSession {
    phase: ForeignImportPhase,
    report: Option<ScanReport>,
    install_names: BTreeMap<ForeignIdentity, String>,
    selected: BTreeSet<ForeignIdentity>,
    failures: BTreeMap<ForeignIdentity, ForeignFailure>,
}

impl ForeignImportSession {
    pub const fn phase(&self) -> ForeignImportPhase {
        self.phase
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

    /// Starts a scan unless an import batch is already running.
    pub fn begin_scan(&mut self) -> bool {
        if self.phase == ForeignImportPhase::Importing {
            return false;
        }
        self.phase = ForeignImportPhase::Loading;
        self.failures.clear();
        true
    }

    /// Rolls back a scan whose background job could not be queued.
    pub fn cancel_scan(&mut self) {
        if self.phase == ForeignImportPhase::Loading {
            self.phase = if self.report.is_some() { ForeignImportPhase::Ready } else { ForeignImportPhase::Idle };
        }
    }

    /// Applies a fresh [`ScanReport`], settles install names, agent references and fingerprints
    /// against `existing`, reconciles selection (preserving choices on rescan and re-selecting
    /// failed entries that are still importable so the user's next press retries only what failed),
    /// and moves to [`ForeignImportPhase::Ready`].
    pub fn apply_scan(&mut self, mut report: ScanReport, existing: &[ExistingEntry], preserve_selection: bool) {
        settle_batch(&mut report.entries, existing);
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
            report.entries.iter().filter(|entry| can_import_entry(entry)).map(|entry| entry.identity.clone()).collect()
        };
        let still_present: BTreeSet<&ForeignIdentity> = report.entries.iter().map(|entry| &entry.identity).collect();
        self.failures.retain(|id, _| still_present.contains(id));
        for id in self.failures.keys() {
            if report.entries.iter().any(|entry| &entry.identity == id && can_import_entry(entry)) {
                selected.insert(id.clone());
            }
        }
        self.install_names = install_names;
        self.selected = selected;
        self.report = Some(report);
        self.phase = ForeignImportPhase::Ready;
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

    /// Starts an import batch over every selected, importable entry. Only allowed in
    /// [`ForeignImportPhase::Ready`]; a second press while importing or while a rescan is loading
    /// returns `None`.
    pub fn take_batch(&mut self) -> Option<ForeignBatchRunner> {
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
            remaining.push_back(ForeignBatchItem {
                identity: entry.identity.clone(),
                scope: entry.scope,
                install_name,
                plugin,
                extracted: item.secrets.clone(),
                enabled_in_source: !item.disabled_in_source,
                tool_filter: item.tool_filter.clone(),
                content_fingerprint: item.content_fingerprint,
            });
        }
        if remaining.is_empty() {
            return None;
        }
        self.failures.clear();
        self.phase = ForeignImportPhase::Importing;
        Some(ForeignBatchRunner { remaining, imported: 0, succeeded: BTreeSet::new(), failures: BTreeMap::new() })
    }

    /// Settles a finished batch, immediately removing succeeded entries from the selection so they
    /// cannot be re-taken before a rescan settles. Returns `true` when the caller should rescan so
    /// failed entries stay visible and selected while succeeded entries become settled.
    pub fn finish_batch(
        &mut self,
        outcome: ForeignBatchOutcome,
        succeeded: &BTreeSet<ForeignIdentity>,
        failures: BTreeMap<ForeignIdentity, ForeignFailure>,
    ) -> bool {
        self.selected.retain(|id| !succeeded.contains(id));
        self.failures = failures;
        match outcome {
            ForeignBatchOutcome::AllSucceeded { .. } => {
                self.phase = ForeignImportPhase::Ready;
                false
            }
            ForeignBatchOutcome::Partial { .. } | ForeignBatchOutcome::AllFailed { .. } => {
                self.phase = ForeignImportPhase::Loading;
                true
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
    /// Reads one file up to `max_bytes`, returning `(canonical_path, content)`.
    fn read_file(&self, path: &Path, max_bytes: usize) -> Option<(PathBuf, FileContent)>;
    /// Lists every file under `dir` up to `max_depth` levels matching `extension`, returning
    /// `(canonical_path, relative_path, content)`.
    fn read_dir(
        &self,
        dir: &Path,
        extension: &str,
        max_depth: usize,
        max_bytes: usize,
    ) -> Vec<(PathBuf, String, FileContent)>;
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
/// references, calls [`crate::foreign::scan`], and computes unset `${NAME}` warnings per entry.
pub fn scan_places(
    source: &dyn ForeignScanSource,
    home: Option<&Path>,
    project_dir: Option<&Path>,
    open_project: Option<String>,
    existing: Vec<ExistingEntry>,
) -> ScannedPlaces {
    let mut files = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut codex_refs: Vec<(PlaceId, PathBuf, PathBuf, usize, String)> = Vec::new();

    for spec in places(project_dir.is_some()) {
        let Some(root) = (match spec.root {
            PlaceRoot::Home => home,
            PlaceRoot::Project => project_dir,
        }) else {
            continue;
        };
        let target = root.join(spec.relative_path);
        match spec.layout {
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

    let report = scan(&ScanInput { open_project, files, existing });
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
#[allow(clippy::unwrap_used, clippy::expect_used)]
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
        secrets.settle(SecretOutcome::Completed { opened: vec![(need, cred)], unreadable: Vec::new() });

        let components = [(LedgerEntryKind::Mcp, String::from("notes"))];
        let projected = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            committed_need_refs: &refs,
            held_credentials: secrets.of(&key),
            stored_fingerprint_hex: None,
            stored_tool_filter_json: None,
            is_published: true,
        }]);
        let expected_fp = content_fingerprint_of(
            manifest_digest,
            &[("token", secret_digest(&Redacted::new(String::from("FAKE-live-secret"))))],
        );
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].fingerprint, Some(expected_fp));
        assert_eq!(
            decide_foreign_install(&projected, ForeignScope::User, &key.id, expected_fp),
            ForeignInstallDecision::AlreadyCommitted
        );
        let rotated_fp = content_fingerprint_of(
            manifest_digest,
            &[("token", secret_digest(&Redacted::new(String::from("FAKE-new-secret"))))],
        );
        assert_eq!(
            decide_foreign_install(&projected, ForeignScope::User, &key.id, rotated_fp),
            ForeignInstallDecision::Commit
        );

        // When the package is off (no opened secret) but refs are still intact, projection falls back to the stored option hex.
        let empty = PackageSecrets::default();
        let fallback_hex = expected_fp.to_hex();
        let projected_off = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            committed_need_refs: &refs,
            held_credentials: empty.of(&key),
            stored_fingerprint_hex: Some(&fallback_hex),
            stored_tool_filter_json: None,
            is_published: true,
        }]);
        assert_eq!(projected_off[0].fingerprint, Some(expected_fp));

        // When credentials were cleared (`committed_need_refs` is empty), fallback is NOT used so re-import is allowed.
        let cleared_refs = BTreeMap::new();
        let projected_cleared = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            committed_need_refs: &cleared_refs,
            held_credentials: empty.of(&key),
            stored_fingerprint_hex: Some(&fallback_hex),
            stored_tool_filter_json: None,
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
        assert!(session.begin_scan());
        session.apply_scan(report_1.clone(), &[], false);
        assert_eq!(session.selected().len(), 2);

        let mut runner = session.take_batch().expect("first press starts batch");
        assert_eq!(session.phase(), ForeignImportPhase::Importing);
        assert!(session.take_batch().is_none(), "second press while importing is a no-op");
        assert!(!session.begin_scan(), "scan cannot interrupt an active batch");

        // First entry fails, second entry still runs and succeeds.
        let first = runner.next_item().unwrap();
        assert_eq!(
            runner.record_step(first.identity.clone(), Err(ForeignFailure::KeyStoreUnavailable)),
            ForeignBatchProgress::Continue
        );
        let second = runner.next_item().unwrap();
        assert_eq!(
            runner.record_step(second.identity.clone(), Ok(true)),
            ForeignBatchProgress::Finished(ForeignBatchOutcome::Partial { imported: 1, failed: 1 })
        );
        let (succeeded, failures) = runner.into_settlement();
        let should_rescan =
            session.finish_batch(ForeignBatchOutcome::Partial { imported: 1, failed: 1 }, &succeeded, failures);
        assert!(should_rescan);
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
            manifest_digest: second_accepted.definition.digest,
            components: &[(LedgerEntryKind::Mcp, second.install_name.clone())],
            declared_need_ids: &[],
            committed_need_refs: &empty_refs,
            held_credentials: empty_secrets.of(&second_key),
            stored_fingerprint_hex: None,
            stored_tool_filter_json: None,
            is_published: true,
        }]);
        let report_2 = scan(&ScanInput {
            open_project: Some(String::from("/proj")),
            files: vec![file],
            existing: existing_after.clone(),
        });
        session.apply_scan(report_2, &existing_after, true);
        assert_eq!(session.phase(), ForeignImportPhase::Ready);
        assert_eq!(session.selected().len(), 1);
        assert!(session.selected().contains(&first.identity), "only the failed entry is selected for the second press");

        let mut retry_runner = session.take_batch().expect("second press retries only the failed entry");
        let retried = retry_runner.next_item().unwrap();
        assert_eq!(retried.identity, first.identity);
        assert!(retry_runner.next_item().is_none());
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
        secrets.settle(SecretOutcome::Completed { opened: Vec::new(), unreadable: vec![need] });
        let stored_fp =
            content_fingerprint_of(manifest_digest, &[("token", Sha256Digest::hash_bytes(b"old"))]).to_hex();
        let components = [(LedgerEntryKind::Mcp, String::from("notes"))];
        let projected = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            committed_need_refs: &refs,
            held_credentials: secrets.of(&key),
            stored_fingerprint_hex: Some(&stored_fp),
            stored_tool_filter_json: None,
            is_published: true,
        }]);
        assert_eq!(projected[0].fingerprint, None, "unreadable secret must not be treated as still present");
    }

    #[test]
    fn finish_batch_drops_succeeded_and_loading_blocks_take_batch() {
        let file = mcp_source(
            PlaceId::ClaudeProjectMcp,
            "/proj/.mcp.json",
            r#"{"mcpServers":{"alpha":{"command":"npx","args":["-y","@a/alpha"]},"beta":{"command":"npx","args":["-y","@a/beta"]}}}"#,
        );
        let report =
            scan(&ScanInput { open_project: Some(String::from("/proj")), files: vec![file], existing: Vec::new() });
        let mut session = ForeignImportSession::default();
        assert!(session.begin_scan());
        session.apply_scan(report, &[], false);
        let mut runner = session.take_batch().unwrap();
        let first = runner.next_item().unwrap();
        assert_eq!(
            runner.record_step(first.identity.clone(), Err(ForeignFailure::WriteFailed)),
            ForeignBatchProgress::Continue
        );
        let second = runner.next_item().unwrap();
        assert_eq!(
            runner.record_step(second.identity.clone(), Ok(true)),
            ForeignBatchProgress::Finished(ForeignBatchOutcome::Partial { imported: 1, failed: 1 })
        );
        let (succeeded, failures) = runner.into_settlement();
        assert!(session.finish_batch(ForeignBatchOutcome::Partial { imported: 1, failed: 1 }, &succeeded, failures));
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
        let report =
            scan(&ScanInput { open_project: Some(String::from("/proj")), files: vec![file], existing: Vec::new() });
        let existing = vec![ExistingEntry {
            kind: ForeignKind::McpServer,
            name: String::from("docs"),
            scope: ForeignScope::User,
            package_id: Some(PackageId::new("acme:docs").unwrap()),
            fingerprint: None,
        }];
        let mut session = ForeignImportSession::default();
        session.apply_scan(report, &existing, false);
        let mut runner = session.take_batch().unwrap();
        let item = runner.next_item().unwrap();
        assert_eq!(item.install_name, "docs-project");
        let accepted = item.plugin.unwrap().accept().unwrap();
        let key = PackageKey {
            id: accepted.definition.id.clone(),
            scope: InstallScope::Project { project_id: codepuppy_contracts::entities::ProjectId::new("proj").unwrap() },
        };
        let empty_refs = BTreeMap::new();
        let projected = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            manifest_digest: accepted.definition.digest,
            components: &[(LedgerEntryKind::Mcp, item.install_name.clone())],
            declared_need_ids: &[],
            committed_need_refs: &empty_refs,
            held_credentials: PackageSecrets::default().of(&key),
            stored_fingerprint_hex: None,
            stored_tool_filter_json: None,
            is_published: true,
        }]);
        assert_eq!(
            decide_foreign_install(
                &projected,
                ForeignScope::Project,
                &accepted.definition.id,
                item.content_fingerprint
            ),
            ForeignInstallDecision::AlreadyCommitted
        );
    }
}
