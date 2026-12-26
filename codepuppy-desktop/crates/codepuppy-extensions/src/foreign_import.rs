//! Pure domain rules for one-click Claude Code / Codex takeover imports (U-37):
//! * Which discovered entry gets which install name (`assign_install_names`, `apply_install_name`).
//! * Existing-entry projection, unified content fingerprinting, and idempotency against double
//!   presses (`project_existing_entries`, `content_fingerprint_of`, `decide_foreign_install`).
//! * Batch execution and retry semantics: a single failing entry never stops the rest of the batch,
//!   a second press while importing is ignored, and after a partial failure rescanning keeps already
//!   imported entries settled while re-selecting only the failed entries for the next press
//!   (`ForeignImportSession`, `ForeignBatchRunner`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use codepuppy_contracts::entities::{InstallScope, PackageId};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, Sha256Hasher};
use serde_json::Value;

use crate::admission::LedgerEntryKind;
use crate::conversion::ConvertedPlugin;
use crate::conversion::local::package_name;
use crate::foreign::{
    EntryOutcome, ExistingEntry, ExistingMatch, ExtractedSecret, ForeignEntry, ForeignIdentity, ForeignKind,
    ForeignScope, ForeignTool, ScanReport,
};
use crate::key::PackageKey;
use crate::secrets::{MAX_SECRET_BYTES, PackageSecretView};
use crate::settings::SettingRefusal;

/// Package option key storing a foreign entry's content fingerprint as a fallback when its secrets
/// are not currently opened (disabled package or locked key store).
pub const FOREIGN_FINGERPRINT_OPTION: &str = "_codepuppy_foreign_fingerprint";

const OWN_COMMANDS: [&str; 3] = ["init", "review", "customize-opencode"];

/// One-way SHA-256 digest of a redacted secret value, matching [`crate::foreign::SecretValue::digest`].
pub fn secret_digest(value: &Redacted<String>) -> Sha256Digest {
    Sha256Digest::hash_bytes(value.expose_secret().as_bytes())
}

/// Content fingerprint covering a foreign package's canonical manifest digest and every extracted
/// credential digest (by sorted entry id).
pub fn content_fingerprint_of(manifest_digest: Sha256Digest, need_digests: &[(&str, Sha256Digest)]) -> Sha256Digest {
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
    hasher.finalize()
}

/// Whether `entry` is currently importable (new, changed, or same-identity — never unchanged or unimportable).
pub const fn can_import_entry(entry: &ForeignEntry) -> bool {
    matches!(entry.outcome, EntryOutcome::Importable(_)) && !matches!(entry.existing, ExistingMatch::Unchanged)
}

fn is_valid_install_name(kind: ForeignKind, name: &str, taken: &BTreeSet<(ForeignKind, String)>) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(char::is_control)
        && !(kind == ForeignKind::Command && OWN_COMMANDS.contains(&name))
        && !taken.contains(&(kind, name.to_owned()))
}

fn disambiguate_name(
    base: &str,
    tool: ForeignTool,
    scope: ForeignScope,
    kind: ForeignKind,
    taken: &BTreeSet<(ForeignKind, String)>,
) -> String {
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
/// imported names for matching `package_id`s, reserving unrelated installed names and built-in
/// commands, and deterministically disambiguating collisions.
pub fn assign_install_names(entries: &[ForeignEntry], existing: &[ExistingEntry]) -> BTreeMap<ForeignIdentity, String> {
    let mut taken: BTreeSet<(ForeignKind, String)> = BTreeSet::new();
    let mut assigned: BTreeMap<ForeignIdentity, String> = BTreeMap::new();
    let mut matched_existing: BTreeSet<usize> = BTreeSet::new();
    let mut matched_entries: BTreeSet<usize> = BTreeSet::new();

    // Pass 1: already-imported entries matched by stable `package_id` keep their installed name.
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

/// Applies the chosen `install_name` to a converted plugin's package display name and primary entry.
pub fn apply_install_name(plugin: &ConvertedPlugin, install_name: &str) -> ConvertedPlugin {
    let pkg_name = package_name(install_name);
    let current_source = plugin.definition["entries"][0]["sourceName"].as_str();
    let current_pkg = plugin.definition["name"].as_str();
    if current_source == Some(install_name) && current_pkg == Some(pkg_name.as_str()) {
        return plugin.clone();
    }
    let mut updated = plugin.clone();
    updated.definition["name"] = Value::String(pkg_name);
    if let Some(entry) = updated.definition["entries"].as_array_mut().and_then(|arr| arr.first_mut()) {
        entry["sourceName"] = Value::String(install_name.to_owned());
    }
    updated
}

/// Produces the ready-to-install [`ConvertedPlugin`] for `entry` under `install_name`, stamping its
/// stable `local:` package id from `entry.identity`.
pub fn plugin_for_install(entry: &ForeignEntry, install_name: &str) -> Option<ConvertedPlugin> {
    let EntryOutcome::Importable(item) = &entry.outcome else { return None };
    let mut plugin = apply_install_name(&item.plugin, install_name);
    plugin.definition["id"] = Value::String(entry.identity.package_id_str().to_owned());
    Some(plugin)
}

/// One committed package projected from the ledger for [`project_existing_entries`].
pub struct CommittedForeignPackage<'a> {
    pub key: &'a PackageKey,
    pub manifest_digest: Sha256Digest,
    pub components: &'a [(LedgerEntryKind, String)],
    pub declared_need_ids: &'a [&'a str],
    pub held_credentials: PackageSecretView<'a>,
    pub stored_fingerprint_hex: Option<&'a str>,
}

/// Projects committed ledger packages into [`ExistingEntry`] rows for [`crate::foreign::scan`],
/// recomputing each `local:` foreign package's fingerprint from its opened credentials (or falling
/// back to its stored fingerprint option when disabled or while the key store is unavailable).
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
    if !package.key.id.as_str().starts_with("local:") {
        return None;
    }
    if package.declared_need_ids.is_empty() {
        return Some(content_fingerprint_of(package.manifest_digest, &[]));
    }
    let mut digests = Vec::with_capacity(package.declared_need_ids.len());
    for need_id in package.declared_need_ids {
        match package.held_credentials.state(need_id) {
            Some(crate::secrets::SecretState::Open(cred)) => {
                digests.push((*need_id, secret_digest(&cred.value)));
            }
            _ => {
                digests.clear();
                break;
            }
        }
    }
    if digests.len() == package.declared_need_ids.len() {
        return Some(content_fingerprint_of(package.manifest_digest, &digests));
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
            Ok(true) => self.imported += 1,
            Ok(false) => {}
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

    pub fn failures(&self) -> &BTreeMap<ForeignIdentity, ForeignFailure> {
        &self.failures
    }

    pub fn into_failures(self) -> BTreeMap<ForeignIdentity, ForeignFailure> {
        self.failures
    }
}

/// Pure domain state machine for one window's foreign-import dialog: selection defaults, rescan
/// reconciliation, double-press suppression while importing, and retrying only failed entries.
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

    /// Applies a fresh [`ScanReport`], assigns deterministic install names, reconciles selection
    /// (preserving choices on rescan and re-selecting failed entries that are still importable so
    /// the user's next press retries only what failed), and moves to [`ForeignImportPhase::Ready`].
    pub fn apply_scan(&mut self, report: ScanReport, existing: &[ExistingEntry], preserve_selection: bool) {
        let install_names = assign_install_names(&report.entries, existing);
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

    /// Toggles selection of the entry at `index`; ignored while importing or if not importable.
    pub fn toggle(&mut self, index: usize) {
        if self.phase == ForeignImportPhase::Importing {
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

    /// Starts an import batch over every selected, importable entry. A second press while already
    /// importing (or when nothing is selected) returns `None`.
    pub fn take_batch(&mut self) -> Option<ForeignBatchRunner> {
        if self.phase == ForeignImportPhase::Importing {
            return None;
        }
        let report = self.report.as_ref()?;
        let mut remaining = VecDeque::new();
        for entry in &report.entries {
            if !can_import_entry(entry) || !self.selected.contains(&entry.identity) {
                continue;
            }
            let EntryOutcome::Importable(item) = &entry.outcome else { continue };
            let install_name = self.install_names.get(&entry.identity).cloned().unwrap_or_else(|| entry.name.clone());
            let plugin = plugin_for_install(entry, &install_name).ok_or(ForeignFailure::InvalidDefinition);
            remaining.push_back(ForeignBatchItem {
                identity: entry.identity.clone(),
                scope: entry.scope,
                install_name,
                plugin,
                extracted: item.secrets.clone(),
                enabled_in_source: !item.disabled_in_source,
                content_fingerprint: item.content_fingerprint,
            });
        }
        if remaining.is_empty() {
            return None;
        }
        self.failures.clear();
        self.phase = ForeignImportPhase::Importing;
        Some(ForeignBatchRunner { remaining, imported: 0, failures: BTreeMap::new() })
    }

    /// Settles a finished batch. Returns `true` when the caller should rescan so failed entries
    /// stay visible and selected while succeeded entries become settled.
    pub fn finish_batch(
        &mut self,
        outcome: ForeignBatchOutcome,
        failures: BTreeMap<ForeignIdentity, ForeignFailure>,
    ) -> bool {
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

    /// Aborts an in-flight batch (for example after an account switch or lost task) back to Ready.
    pub fn abort_batch(&mut self) {
        if self.phase == ForeignImportPhase::Importing {
            self.phase = ForeignImportPhase::Ready;
        }
    }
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
            held_credentials: secrets.of(&key),
            stored_fingerprint_hex: None,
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

        // When the package is off (no opened secret), projection falls back to the stored option hex.
        let empty = PackageSecrets::default();
        let fallback_hex = expected_fp.to_hex();
        let projected_off = project_existing_entries(&[CommittedForeignPackage {
            key: &key,
            manifest_digest,
            components: &components,
            declared_need_ids: &["token"],
            held_credentials: empty.of(&key),
            stored_fingerprint_hex: Some(&fallback_hex),
        }]);
        assert_eq!(projected_off[0].fingerprint, Some(expected_fp));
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
        let should_rescan =
            session.finish_batch(ForeignBatchOutcome::Partial { imported: 1, failed: 1 }, runner.into_failures());
        assert!(should_rescan);
        assert_eq!(session.phase(), ForeignImportPhase::Loading);

        // Rescan sees second entry already committed (Unchanged) and first entry still New.
        let second_fp = second.content_fingerprint;
        let existing_after = vec![ExistingEntry {
            kind: ForeignKind::McpServer,
            name: second.install_name.clone(),
            scope: second.scope,
            package_id: second.identity.package_id(),
            fingerprint: Some(second_fp),
        }];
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
}
