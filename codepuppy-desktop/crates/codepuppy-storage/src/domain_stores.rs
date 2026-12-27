//! Owner-only, atomically replaced documents of the remaining controlled paths: the engine's runtime
//! snapshot, custom providers, policy documents, automation definitions and runs, cloud state, the texts
//! that were not sent and what was typed in files and not saved.
//! Reads never create, rename or repair anything; each commit is one [`write_durable`]. The stores own
//! paths and durability; a document's encoding is the domain's, except the published wire documents this
//! crate checks for the engine and the published reader (the runtime snapshot, custom providers).

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use codepuppy_contracts::entities::{AutomationId, AutomationRunId};
use codepuppy_contracts::layout::{CloudStateFile, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_session::UnsentTexts;
use codepuppy_workspace::UnsavedFiles;

use crate::custom_providers_document::{CustomProvidersDocumentV1, CustomProvidersInvalid};
use crate::io::{WriteHardening, classify, read_raw, write_durable};
use crate::layout::cloud_state_path;
use crate::packages_db::LedgerCommit;
use crate::quarantine::Quarantine;
use crate::runtime_snapshot::ExtensionRuntimeSnapshotV1;

/// One owner-only document at a fixed path.
#[derive(Clone)]
pub(crate) struct DocumentFile {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl DocumentFile {
    pub(crate) fn new(path: &Path, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path: path.to_path_buf(), hardening }
    }

    pub(crate) fn read(&self) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.path)
    }

    pub(crate) fn commit(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }
}

impl std::fmt::Debug for DocumentFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentFile").field("path", &self.path).finish_non_exhaustive()
    }
}

/// The engine's only installation and trust input (`ExtensionRuntimeSnapshotV1`). Whatever is installed is published
/// only from committed ledger rows: that needs a [`LedgerCommit`], which only a committed `packages.db` transaction
/// or a completed recovery hands out.
#[derive(Clone, Debug)]
pub struct ExtensionRuntimeSnapshotStore {
    file: DocumentFile,
}

impl ExtensionRuntimeSnapshotStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { file: DocumentFile::new(layout.path(LayoutKey::RuntimeSnapshot), hardening) }
    }

    pub fn path(&self) -> &Path {
        &self.file.path
    }

    pub fn read(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.file.read()
    }

    /// Atomically replaces the snapshot with pre-encoded `snapshot` bytes from the ledger state
    /// `committed` proves durable. Prefer [`publish_typed`](Self::publish_typed): these bytes are not
    /// checked against the published contract.
    pub fn publish(&self, _committed: &LedgerCommit, snapshot: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.file.commit(snapshot)
    }

    /// Atomically replaces the snapshot with `snapshot`, derived by
    /// [`PackagesDb::runtime_snapshot`](crate::PackagesDb::runtime_snapshot) from the ledger state
    /// `committed` proves durable, in the published contract's encoding.
    pub fn publish_typed(
        &self,
        _committed: &LedgerCommit,
        snapshot: &ExtensionRuntimeSnapshotV1,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        self.write(snapshot)
    }

    /// Atomically replaces the snapshot with one that says that nothing is installed, for a data root without a
    /// ledger. The first change of a ledger that is created counts more than it. An engine without any snapshot
    /// starts no connector but a project's, not those of the user's own configuration either.
    pub fn publish_nothing_installed(&self) -> Result<(), MutationFailure<StorageFailure>> {
        self.write(&ExtensionRuntimeSnapshotV1 {
            revision: 0,
            project_trust: Vec::new(),
            enabled_skill_dirs: Vec::new(),
            packages: Vec::new(),
        })
    }

    fn write(&self, snapshot: &ExtensionRuntimeSnapshotV1) -> Result<(), MutationFailure<StorageFailure>> {
        let bytes = snapshot.encode().map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.file.commit(&bytes)
    }
}

/// The user's custom model providers document.
#[derive(Clone, Debug)]
pub struct CustomProvidersFileStore {
    file: DocumentFile,
    quarantine: Quarantine,
}

impl CustomProvidersFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        let path = layout.path(LayoutKey::CustomProviders);
        let quarantine = Quarantine::new(layout.path(LayoutKey::Backups), path);
        Self { file: DocumentFile::new(path, hardening), quarantine }
    }

    pub fn path(&self) -> &Path {
        &self.file.path
    }

    pub fn read(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.file.read()
    }

    pub fn commit(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.file.commit(bytes)
    }

    /// The stored document, checked as the published reader checks it; `None` when the user never added
    /// an endpoint. A document that fails a check is reported, never treated as empty.
    pub fn read_document(&self) -> Result<Option<CustomProvidersDocumentV1>, CustomProvidersDocumentError> {
        match self.file.read().map_err(CustomProvidersDocumentError::Storage)? {
            RawReadOutcome::Missing => Ok(None),
            RawReadOutcome::Bytes(bytes) => {
                CustomProvidersDocumentV1::decode(&bytes).map(Some).map_err(CustomProvidersDocumentError::Invalid)
            }
        }
    }

    /// Replaces the document with `document` in the published writer's bytes. An invalid list is refused
    /// before anything is written.
    pub fn write_document(
        &self,
        document: &CustomProvidersDocumentV1,
    ) -> Result<(), MutationFailure<CustomProvidersDocumentError>> {
        let bytes = document
            .encode()
            .map_err(|invalid| MutationFailure::definite(CustomProvidersDocumentError::Invalid(invalid)))?;
        self.file.commit(&bytes).map_err(|failure| match failure {
            MutationFailure::Definite { error } => {
                MutationFailure::definite(CustomProvidersDocumentError::Storage(error))
            }
            MutationFailure::Ambiguous { correlation_id, cause } => {
                MutationFailure::Ambiguous { correlation_id, cause }
            }
        })
    }

    /// The explicit repair of a document that is damaged: keeps its bytes as the next copy under the
    /// backups directory and takes it away, so that the next endpoint starts a new one. Without that
    /// copy the document stays where it is.
    pub fn set_aside(&self) -> Result<(), StorageFailure> {
        let RawReadOutcome::Bytes(bytes) = self.file.read()? else { return Ok(()) };
        self.quarantine.keep(&bytes, self.file.hardening.as_ref())?;
        fs::remove_file(&self.file.path).map_err(|error| classify(&error))
    }
}

/// Why the custom providers document could not be read or written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustomProvidersDocumentError {
    #[error(transparent)]
    Storage(StorageFailure),
    #[error(transparent)]
    Invalid(CustomProvidersInvalid),
}

/// The policy documents with a controlled path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PolicyDocument {
    /// Saved capability rules of the permission domain.
    CapabilityRules,
    /// Sites the egress fence admits.
    EgressSites,
    /// Granted egress passes, one JSON object per line.
    EgressPasses,
    /// Materialized built-in governance the engine reads.
    GovernanceMaterialized,
}

impl PolicyDocument {
    pub const ALL: [PolicyDocument; 4] =
        [Self::CapabilityRules, Self::EgressSites, Self::EgressPasses, Self::GovernanceMaterialized];

    const fn layout_key(self) -> LayoutKey {
        match self {
            Self::CapabilityRules => LayoutKey::PolicyCapabilityRules,
            Self::EgressSites => LayoutKey::EgressSites,
            Self::EgressPasses => LayoutKey::EgressPasses,
            Self::GovernanceMaterialized => LayoutKey::GovernanceMaterialized,
        }
    }
}

/// Every [`PolicyDocument`] of one data root. A clone writes the same documents, one change at a time.
#[derive(Clone)]
pub struct PolicyJsonStores {
    layout: ResolvedDataLayout,
    hardening: Arc<dyn WriteHardening>,
    /// Held from the read of a document to its commit, by whoever changes a part of what is in it.
    pub(crate) changing: Arc<Mutex<()>>,
}

impl std::fmt::Debug for PolicyJsonStores {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PolicyJsonStores").field("root", &self.layout.root()).finish_non_exhaustive()
    }
}

impl PolicyJsonStores {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { layout: layout.clone(), hardening, changing: Arc::default() }
    }

    pub fn path(&self, document: PolicyDocument) -> &Path {
        self.layout.path(document.layout_key())
    }

    /// The write-locations document of this data root (where allowed install destinations live).
    pub fn write_locations(&self) -> crate::write_locations_store::WriteLocationsStore {
        crate::write_locations_store::WriteLocationsStore::new(&self.layout, Arc::clone(&self.hardening))
    }

    fn file(&self, document: PolicyDocument) -> DocumentFile {
        DocumentFile::new(self.path(document), Arc::clone(&self.hardening))
    }

    pub fn read(&self, document: PolicyDocument) -> Result<RawReadOutcome, StorageFailure> {
        self.file(document).read()
    }

    pub fn commit(&self, document: PolicyDocument, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.file(document).commit(bytes)
    }

    /// Writes `lines` after the first `end` bytes of a document that holds one record per line; what a write
    /// that broke off left behind those goes. It is refused when the document is shorter than that by now.
    pub fn append(&self, document: PolicyDocument, end: usize, lines: &[u8]) -> Result<(), StorageFailure> {
        let failed = |error: std::io::Error| classify(&error);
        let opened = OpenOptions::new().write(true).open(self.path(document));
        let mut file = match opened {
            Err(error) if error.kind() == ErrorKind::NotFound && end == 0 => {
                return match self.commit(document, lines) {
                    Err(MutationFailure::Definite { error }) => Err(error),
                    // They may not outlast a crash, like all that follow.
                    Ok(()) | Err(MutationFailure::Ambiguous { .. }) => Ok(()),
                };
            }
            opened => opened.map_err(failed)?,
        };
        let end = u64::try_from(end).map_err(|_| StorageFailure::Other)?;
        if file.metadata().map_err(failed)?.len() < end {
            return Err(StorageFailure::Other);
        }
        file.set_len(end).and_then(|()| file.seek(SeekFrom::End(0))).map_err(failed)?;
        file.write_all(lines).map_err(failed)
    }
}

/// Files of one automation run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AutomationRunFile {
    /// Machine-readable run status.
    Status,
    /// The run's report for the user.
    Report,
}

impl AutomationRunFile {
    const fn file_name(self) -> &'static str {
        match self {
            Self::Status => "status.json",
            Self::Report => "report.md",
        }
    }
}

const DEFINITION_SUFFIX: &str = ".json";
const RUNS_DIR: &str = "runs";
/// The automation domain's single tasks-and-runs ledger. Its name starts with `.`, so it can never
/// be taken for a definition (a definition's id is a segment, which does not start with `.`).
const LEDGER_FILE: &str = ".ledger.json";

/// One path segment the automation tree may use: letters, digits, `.`, `_` and `-`, not starting with
/// `.`. Anything else could leave the automations directory and is refused.
fn segment(text: &str) -> Result<&str, StorageFailure> {
    let valid = !text.is_empty()
        && !text.starts_with('.')
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if valid { Ok(text) } else { Err(StorageFailure::OutsideDataRoot) }
}

/// Automation definitions (`<automations>/<id>.json`) and run files
/// (`<automations>/runs/<id>/<run>/{status.json,report.md}`), all confined to the automations directory.
#[derive(Clone)]
pub struct AutomationsFileStore {
    root: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl std::fmt::Debug for AutomationsFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutomationsFileStore").field("root", &self.root).finish_non_exhaustive()
    }
}

impl AutomationsFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { root: layout.path(LayoutKey::Automations).to_path_buf(), hardening }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Path of an automation's definition.
    pub fn definition_path(&self, automation: &AutomationId) -> Result<PathBuf, StorageFailure> {
        Ok(self.root.join(format!("{}{DEFINITION_SUFFIX}", segment(automation.as_str())?)))
    }

    /// Directory of one run's files.
    pub fn run_dir(&self, automation: &AutomationId, run: &AutomationRunId) -> Result<PathBuf, StorageFailure> {
        Ok(self.root.join(RUNS_DIR).join(segment(automation.as_str())?).join(segment(run.as_str())?))
    }

    pub fn run_file_path(
        &self,
        automation: &AutomationId,
        run: &AutomationRunId,
        file: AutomationRunFile,
    ) -> Result<PathBuf, StorageFailure> {
        Ok(self.run_dir(automation, run)?.join(file.file_name()))
    }

    pub fn read_definition(&self, automation: &AutomationId) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.definition_path(automation)?)
    }

    pub fn commit_definition(
        &self,
        automation: &AutomationId,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let path = self.definition_path(automation).map_err(MutationFailure::definite)?;
        write_durable(&path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }

    /// Path of the automation domain's tasks-and-runs ledger.
    pub fn ledger_path(&self) -> PathBuf {
        self.root.join(LEDGER_FILE)
    }

    /// The tasks-and-runs ledger as stored; reading never creates it.
    pub fn read_ledger(&self) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.ledger_path())
    }

    /// Replaces the tasks-and-runs ledger in one durable write.
    pub fn commit_ledger(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.ledger_path(), bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }

    /// Removes a definition; an absent one is already removed. Its runs are kept.
    pub fn remove_definition(&self, automation: &AutomationId) -> Result<(), MutationFailure<StorageFailure>> {
        let path = self.definition_path(automation).map_err(MutationFailure::definite)?;
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(MutationFailure::definite(classify(&error))),
        }
        self.hardening.sync_directory(&self.root).map_err(|_| MutationFailure::Ambiguous {
            correlation_id: path.display().to_string(),
            cause: codepuppy_contracts::primitives::AmbiguousCause::DurabilityUnconfirmed,
        })
    }

    /// Ids of every stored definition, sorted. Files that are not a definition are ignored.
    pub fn definitions(&self) -> Result<Vec<AutomationId>, StorageFailure> {
        let listing = match fs::read_dir(&self.root) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(classify(&error)),
            Ok(listing) => listing,
        };
        let mut ids = Vec::new();
        for entry in listing {
            let entry = entry.map_err(|error| classify(&error))?;
            if !entry.file_type().map_err(|error| classify(&error))?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let id = name
                .to_str()
                .and_then(|name| name.strip_suffix(DEFINITION_SUFFIX))
                .filter(|stem| segment(stem).is_ok())
                .and_then(|stem| AutomationId::new(stem).ok());
            ids.extend(id);
        }
        ids.sort();
        Ok(ids)
    }

    pub fn read_run_file(
        &self,
        automation: &AutomationId,
        run: &AutomationRunId,
        file: AutomationRunFile,
    ) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.run_file_path(automation, run, file)?)
    }

    pub fn commit_run_file(
        &self,
        automation: &AutomationId,
        run: &AutomationRunId,
        file: AutomationRunFile,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let path = self.run_file_path(automation, run, file).map_err(MutationFailure::definite)?;
        write_durable(&path, bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }
}

/// The automation domain's state document is this directory's ledger file; definitions and run
/// files are never read or written through it.
impl codepuppy_automation::AutomationStoragePort for AutomationsFileStore {
    fn read(&self) -> Result<RawReadOutcome, StorageFailure> {
        self.read_ledger()
    }

    fn write(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.commit_ledger(bytes)
    }
}

/// The document of the unsent texts inside the data root's state.
const UNSENT_TEXTS_FILE: &str = "drafts.json";

/// The texts that were typed in the chats and not sent. A data clear takes them with the rest.
#[derive(Clone, Debug)]
pub struct UnsentTextsFileStore {
    file: DocumentFile,
}

impl UnsentTextsFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { file: DocumentFile::new(&layout.path(LayoutKey::State).join(UNSENT_TEXTS_FILE), hardening) }
    }

    pub fn path(&self) -> &Path {
        &self.file.path
    }

    /// The texts as they are kept. There are none where nothing can be read.
    pub fn read(&self) -> UnsentTexts {
        match self.file.read() {
            Ok(RawReadOutcome::Bytes(bytes)) => UnsentTexts::decode(&bytes),
            Ok(RawReadOutcome::Missing) | Err(_) => UnsentTexts::default(),
        }
    }

    pub fn commit(&self, texts: &UnsentTexts) -> Result<(), MutationFailure<StorageFailure>> {
        self.file.commit(&texts.encode())
    }
}

/// The document of the unsaved files inside the data root's state.
const UNSAVED_FILES_FILE: &str = "unsaved-files.json";

/// What was typed in files and is not in them. A data clear takes it with the rest.
#[derive(Clone, Debug)]
pub struct UnsavedFilesStore {
    file: DocumentFile,
}

impl UnsavedFilesStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { file: DocumentFile::new(&layout.path(LayoutKey::State).join(UNSAVED_FILES_FILE), hardening) }
    }

    pub fn path(&self) -> &Path {
        &self.file.path
    }

    /// The files as they are kept. There are none where nothing can be read.
    pub fn read(&self) -> UnsavedFiles {
        match self.file.read() {
            Ok(RawReadOutcome::Bytes(bytes)) => UnsavedFiles::decode(&bytes),
            Ok(RawReadOutcome::Missing) | Err(_) => UnsavedFiles::default(),
        }
    }

    pub fn commit(&self, files: &UnsavedFiles) -> Result<(), MutationFailure<StorageFailure>> {
        self.file.commit(&files.encode())
    }
}

/// Cloud-owned state (D3): pending runs and the chat archive cursor live in the cloud state directory,
/// never in the application lifecycle file.
#[derive(Clone)]
pub struct CloudStateFileStore {
    layout: ResolvedDataLayout,
    hardening: Arc<dyn WriteHardening>,
}

impl std::fmt::Debug for CloudStateFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudStateFileStore").field("root", &self.layout.root()).finish_non_exhaustive()
    }
}

impl CloudStateFileStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { layout: layout.clone(), hardening }
    }

    pub fn path(&self, file: CloudStateFile) -> PathBuf {
        cloud_state_path(&self.layout, file)
    }

    pub fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
        read_raw(&self.path(file))
    }

    pub fn commit(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        write_durable(&self.path(file), bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }
}

/// The cloud domain's state files are this store's files.
impl codepuppy_cloud::CloudStoragePorts for CloudStateFileStore {
    fn read(&self, file: CloudStateFile) -> Result<RawReadOutcome, StorageFailure> {
        CloudStateFileStore::read(self, file)
    }

    fn write(&self, file: CloudStateFile, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
        self.commit(file, bytes)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{CanonicalDirectory, ProjectId};
    use codepuppy_contracts::primitives::UtcTimestamp;

    use super::*;
    use crate::packages_db::{PackagesDb, ProjectTrustRecord, TrustDecision, TxOp};
    use crate::test_support::root;

    const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_766_275_200_000);

    #[test]
    fn unsaved_files_are_kept_for_their_owner_and_read_without_making_anything() {
        let (root, layout, hardening) = root("stores-unsaved");
        let store = UnsavedFilesStore::new(&layout, hardening.clone());
        assert_eq!(store.read(), UnsavedFiles::default());
        assert!(!root.0.exists(), "reading makes nothing");
        let files = UnsavedFiles::decode(
            br#"{"v":1,"files":[{"directory":"/repo","path":"a.txt","base":"one\n","text":"mine\n","line":0}]}"#,
        );
        assert_ne!(files, UnsavedFiles::default());
        store.commit(&files).unwrap();
        assert_eq!((store.path(), store.read()), (root.0.join("state").join("unsaved-files.json").as_path(), files));
        assert!(hardening.restricted() > 0);
    }

    #[test]
    fn unsent_texts_are_kept_for_their_owner_and_read_without_making_anything() {
        let (root, layout, hardening) = root("stores-unsent");
        let store = UnsentTextsFileStore::new(&layout, hardening.clone());
        assert_eq!(store.read(), UnsentTexts::default());
        assert!(!root.0.exists(), "reading makes nothing");
        let texts = UnsentTexts::decode(
            br#"{"v":7,"pressed":3,"drafts":{"1":{"revision":1,"key":{"window":1,"workspace":"ws_1"},"typed":2,"text":"a new idea"}}}"#,
        );
        assert_eq!(texts.of(None), Some("a new idea"));
        store.commit(&texts).unwrap();
        assert_eq!(store.path(), root.0.join("state").join("drafts.json"));
        assert_eq!((store.read(), hardening.restricted() > 0), (texts, true));
        fs::write(store.path(), b"{").unwrap();
        assert_eq!(store.read(), UnsentTexts::default());
    }

    #[test]
    fn the_runtime_snapshot_is_published_from_committed_ledger_state() {
        let (root, layout, hardening) = root("stores-snapshot");
        let db = PackagesDb::open(&layout, hardening.clone()).unwrap();
        let store = ExtensionRuntimeSnapshotStore::new(&layout, hardening.clone());
        assert_eq!(store.read(), Ok(RawReadOutcome::Missing));
        let recovered = db.recover_incomplete_transactions(AT).unwrap();
        store.publish(recovered.proof(), br#"{"v":1,"revision":1,"packages":[]}"#).unwrap();
        let committed = db
            .record_project_trust_tx(&ProjectTrustRecord {
                project: ProjectId::new("project-7f").unwrap(),
                path: CanonicalDirectory::new("/Users/a/project").unwrap(),
                decision: TrustDecision::Trusted,
                prompt_version: 1,
                decided_at: AT,
            })
            .unwrap();
        assert!(committed.after_commit().runtime_snapshot);
        store.publish(committed.proof(), br#"{"v":1,"revision":2,"packages":[]}"#).unwrap();
        db.finish(committed, AT).unwrap();
        assert_eq!(store.read(), Ok(RawReadOutcome::Bytes(br#"{"v":1,"revision":2,"packages":[]}"#.to_vec())));
        assert_eq!(store.path(), root.0.join("state").join("engine").join("runtime-snapshot.json"));
        let prepared = db.begin(TxOp::Install, AT).unwrap();
        assert!(!prepared.staging_dir().starts_with(store.path().parent().unwrap()));
        db.abort(&prepared, AT).unwrap();
    }

    #[test]
    fn custom_providers_and_policy_documents_round_trip_atomically() {
        let (root, layout, hardening) = root("stores-policy");
        let providers = CustomProvidersFileStore::new(&layout, hardening.clone());
        assert_eq!(providers.read(), Ok(RawReadOutcome::Missing));
        assert!(!root.0.exists(), "a read creates nothing");
        providers.commit(br#"{"v":1,"providers":[]}"#).unwrap();
        providers.commit(br#"{"v":1,"providers":[{"id":"local"}]}"#).unwrap();
        assert_eq!(providers.read(), Ok(RawReadOutcome::Bytes(br#"{"v":1,"providers":[{"id":"local"}]}"#.to_vec())));
        assert_eq!(providers.path(), root.0.join("state").join("custom-providers.json"));

        let damaged = br#"{"v":1,"providers":[{"id":"#;
        providers.commit(damaged).unwrap();
        providers.set_aside().unwrap();
        assert_eq!(providers.read_document(), Ok(None), "the next endpoint starts a new document");
        let kept = root.0.join("state/backups/custom-providers.corrupt-1.bak");
        assert_eq!(fs::read(&kept).unwrap(), damaged);
        providers.set_aside().unwrap();
        assert_eq!(fs::read_dir(kept.parent().unwrap()).unwrap().count(), 1, "nothing was there to be kept");

        let policy = PolicyJsonStores::new(&layout, hardening.clone());
        let paths: std::collections::BTreeSet<&Path> =
            PolicyDocument::ALL.iter().map(|document| policy.path(*document)).collect();
        assert_eq!(paths.len(), PolicyDocument::ALL.len(), "each document has its own path");
        for (index, document) in PolicyDocument::ALL.into_iter().enumerate() {
            assert_eq!(policy.read(document), Ok(RawReadOutcome::Missing));
            let bytes = format!(r#"{{"document":{index}}}"#);
            policy.commit(document, bytes.as_bytes()).unwrap();
            assert_eq!(policy.read(document), Ok(RawReadOutcome::Bytes(bytes.into_bytes())));
        }
        assert_eq!(policy.path(PolicyDocument::EgressPasses), root.0.join("state").join("egress").join("passes.jsonl"));
        let directory = policy.path(PolicyDocument::EgressSites).parent().unwrap();
        let leftovers: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "no temporary file remains");
        assert_eq!(hardening.restricted(), 4 + PolicyDocument::ALL.len());
    }

    #[test]
    fn lines_go_after_the_whole_ones_of_a_log() {
        let (_root, layout, hardening) = root("stores-log");
        let policy = PolicyJsonStores::new(&layout, hardening);
        let log = PolicyDocument::EgressPasses;
        assert_eq!(policy.append(log, 2, b"b\n"), Err(StorageFailure::Other), "it was never there");
        policy.append(log, 0, b"a\n").unwrap();
        policy.append(log, 2, b"b\nc").unwrap();
        policy.append(log, 4, b"d\n").unwrap();
        assert_eq!(policy.read(log), Ok(RawReadOutcome::Bytes(b"a\nb\nd\n".to_vec())), "the broken line goes");
        assert_eq!(policy.append(log, 7, b"e\n"), Err(StorageFailure::Other), "it is another one by now");
    }

    #[test]
    fn the_typed_custom_providers_document_is_the_published_readers_and_writers() {
        use crate::custom_providers_document::{CustomProviderCompat, CustomProviderRecordV1};
        let (_root, layout, hardening) = root("stores-custom-providers");
        let store = CustomProvidersFileStore::new(&layout, hardening);
        assert_eq!(store.read_document(), Ok(None), "no endpoint added yet");
        let document = CustomProvidersDocumentV1 {
            providers: vec![
                CustomProviderRecordV1 {
                    id: String::from("local"),
                    name: String::from("本机 Ollama"),
                    compat: CustomProviderCompat::Openai,
                    base_url: String::from("http://localhost:11434/v1"),
                    models: vec![String::from("qwen3"), String::from("llava")],
                    image_input: vec![String::from("llava")],
                },
                CustomProviderRecordV1 {
                    id: String::from("relay"),
                    name: String::from("Relay"),
                    compat: CustomProviderCompat::Anthropic,
                    base_url: String::from("https://relay.example.com/v1"),
                    models: vec![String::from("claude-opus-5-5")],
                    image_input: Vec::new(),
                },
            ],
        };
        store.write_document(&document).unwrap();
        assert_eq!(store.read_document(), Ok(Some(document.clone())));

        // The reader of the engine's host accepts the file as is, and in its own canonical form the records
        // give the same bytes.
        let script = r#"
import { readFileSync } from "node:fs"
import { CUSTOM_PROVIDER_TRUTH_VERSION, canonicalCustomProviderRecord, readCustomProviderTruth } from "./host/main/custom-provider-truth.ts"
const logs = []
const read = readCustomProviderTruth(process.env.TRUTH, { readFileSync, log: line => logs.push(line) })
const written = read.ok
  ? JSON.stringify({ v: CUSTOM_PROVIDER_TRUTH_VERSION, providers: read.providers.map(canonicalCustomProviderRecord) }) + "\n"
  : null
console.log(JSON.stringify({ read, logs, written }))
"#;
        let published = crate::test_support::published_script(script, &[("TRUTH", store.path())]);
        assert_eq!(published["logs"], serde_json::json!([]), "{published}");
        assert_eq!(published["read"]["ok"], true, "{published}");
        assert_eq!(published["read"]["providers"][0]["imageInput"], serde_json::json!(["llava"]));
        assert_eq!(
            published["written"].as_str().map(str::as_bytes),
            Some(fs::read(store.path()).unwrap().as_slice()),
            "byte-identical to the canonical records"
        );

        // A document that fails a check is reported, never read as empty and never written.
        let duplicate = CustomProvidersDocumentV1 { providers: vec![document.providers[0].clone(); 2] };
        assert_eq!(
            store.write_document(&duplicate),
            Err(MutationFailure::definite(CustomProvidersDocumentError::Invalid(CustomProvidersInvalid::DuplicateId)))
        );
        assert_eq!(store.read_document(), Ok(Some(document)), "the refused write changed nothing");
        store.commit(br#"{"v":1,"providers":[{"id":"x","name":"X","compat":"openai","baseURL":"https://x.example","models":["m"],"apiKey":"k"}]}"#).unwrap();
        assert_eq!(
            store.read_document(),
            Err(CustomProvidersDocumentError::Invalid(CustomProvidersInvalid::UnexpectedRecordKey))
        );
    }

    #[test]
    fn automation_files_stay_inside_the_automations_directory() {
        let (root, layout, hardening) = root("stores-automations");
        let store = AutomationsFileStore::new(&layout, hardening);
        let automation = AutomationId::new("daily-summary").unwrap();
        let run = AutomationRunId::new("run-20261221").unwrap();
        assert_eq!(store.definitions(), Ok(Vec::new()));
        assert_eq!(store.read_definition(&automation), Ok(RawReadOutcome::Missing));
        store.commit_definition(&automation, br#"{"name":"Daily summary"}"#).unwrap();
        store.commit_definition(&AutomationId::new("weekly").unwrap(), b"{}").unwrap();
        assert_eq!(store.definitions().unwrap(), vec![automation.clone(), AutomationId::new("weekly").unwrap()]);
        store.commit_run_file(&automation, &run, AutomationRunFile::Status, br#"{"status":"ok"}"#).unwrap();
        store.commit_run_file(&automation, &run, AutomationRunFile::Report, b"# Report").unwrap();
        assert_eq!(
            store.read_run_file(&automation, &run, AutomationRunFile::Report),
            Ok(RawReadOutcome::Bytes(b"# Report".to_vec()))
        );
        let run_dir = store.run_dir(&automation, &run).unwrap();
        assert!(run_dir.starts_with(root.0.join("state").join("automations")));
        assert_eq!(store.definitions().unwrap().len(), 2, "the runs directory is not a definition");
        for hostile in ["../escape", "..", ".hidden", "a/b", "a\\b", "c:x"] {
            let id = AutomationId::new(hostile).unwrap();
            assert_eq!(store.definition_path(&id), Err(StorageFailure::OutsideDataRoot), "{hostile}");
            assert_eq!(
                store.run_dir(&automation, &AutomationRunId::new(hostile).unwrap()),
                Err(StorageFailure::OutsideDataRoot)
            );
            assert_eq!(
                store.commit_definition(&id, b"{}"),
                Err(MutationFailure::definite(StorageFailure::OutsideDataRoot))
            );
        }
        store.remove_definition(&automation).unwrap();
        store.remove_definition(&automation).unwrap();
        assert_eq!(store.definitions().unwrap(), vec![AutomationId::new("weekly").unwrap()]);
        assert!(run_dir.join("report.md").is_file(), "removing a definition keeps its runs");
    }

    #[test]
    fn the_automation_ledger_is_one_document_that_is_never_a_definition() {
        let (root, layout, hardening) = root("stores-automation-ledger");
        let store = AutomationsFileStore::new(&layout, hardening);
        assert_eq!(store.read_ledger(), Ok(RawReadOutcome::Missing));
        assert!(!root.0.exists(), "a read creates nothing");
        store.commit_ledger(br#"{"schemaVersion":1,"tasks":[],"runs":[]}"#).unwrap();
        store.commit_ledger(br#"{"schemaVersion":1,"tasks":[{"id":"a"}],"runs":[]}"#).unwrap();
        assert_eq!(
            store.read_ledger(),
            Ok(RawReadOutcome::Bytes(br#"{"schemaVersion":1,"tasks":[{"id":"a"}],"runs":[]}"#.to_vec()))
        );
        assert!(store.ledger_path().starts_with(root.0.join("state").join("automations")));
        store.commit_definition(&AutomationId::new("weekly").unwrap(), b"{}").unwrap();
        assert_eq!(store.definitions().unwrap(), vec![AutomationId::new("weekly").unwrap()]);
    }

    #[test]
    fn cloud_state_never_touches_the_application_lifecycle_file() {
        let (root, layout, hardening) = root("stores-cloud");
        let store = CloudStateFileStore::new(&layout, hardening);
        let app = layout.path(LayoutKey::App).to_path_buf();
        for file in [CloudStateFile::PendingRuns, CloudStateFile::ChatArchiveCursor] {
            assert_eq!(store.read(file), Ok(RawReadOutcome::Missing));
            assert_ne!(store.path(file), app);
            assert!(store.path(file).starts_with(root.0.join("state").join("cloud")));
        }
        store.commit(CloudStateFile::PendingRuns, br#"{"v":1,"runs":[]}"#).unwrap();
        store.commit(CloudStateFile::ChatArchiveCursor, br#"{"cursor":"c-1"}"#).unwrap();
        assert_eq!(
            store.read(CloudStateFile::PendingRuns),
            Ok(RawReadOutcome::Bytes(br#"{"v":1,"runs":[]}"#.to_vec()))
        );
        assert!(!app.exists(), "writing cloud state does not create the app state file");
        assert_ne!(store.path(CloudStateFile::PendingRuns), store.path(CloudStateFile::ChatArchiveCursor));
    }
}
