//! The single serial writer of the settings document (writer `settings-merge`, design §4.7).
//!
//! Every operation holds the queue for its whole read–modify–write–verify cycle: it re-reads
//! the parent document, changes only what its requester owns, commits atomically, then reads
//! the persisted bytes back. Reads never repair; an invalid or corrupt authority is replaced
//! only by [`SettingsService::repair`].
//!
//! The published view lives in its own slot, apart from the queue: [`SettingsService::snapshot`]
//! takes only that slot, held just long enough to clone a pointer, so a reader never waits for
//! a commit (and its fsync) in progress on the queue.
#![allow(
    clippy::result_large_err,
    reason = "SettingsWriteResult is the frozen submission contract; its rejection carries the authoritative value"
)]

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken};
use codepuppy_contracts::settings::{
    CodePuppySettings, SettingsAuthority, SettingsWriteError, SettingsWriteRejection, SettingsWriteResult,
    SettingsWriteSuccess, UpdaterPersistentStateV1, WslServerConfigV1,
};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

use crate::document::{
    RawUiJson, Sections, SettingsDocument, UiPayload, decode_settings_document, encode_settings_document, ui_revision,
};
use crate::merge::rebase;
use crate::sha256::revision_of;
use crate::validate::{checked_ui, validate_ui};
use crate::{Command, DesktopFieldPatch, DocumentState, DomainError, Ports, Snapshot};

/// Authorities remembered so a revision-only submission can still rebase on its base.
const SEEN_CAPACITY: usize = 32;

/// Why the UI preferences cannot be read.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SettingsReadError {
    #[error("the settings document could not be read")]
    ReadFailed,
    /// The stored `ui` section (or the whole document) is unusable until explicitly repaired.
    #[error("the stored UI preferences are invalid and need explicit repair")]
    AuthorityInvalid { revision: RevisionToken },
}

/// The queue's own state; the published snapshot is not in it.
struct Inner {
    seen: VecDeque<SettingsAuthority>,
    /// What the last change of each window made, and which revision that window had been shown then.
    made: BTreeMap<WindowId, (Option<RevisionToken>, SettingsAuthority)>,
}

/// The settings as `window` changes them, which was `shown` them ([`SettingsService::shown_to`]).
pub struct ShownTo<'a, P> {
    service: &'a SettingsService<P>,
    window: WindowId,
    shown: Option<SettingsAuthority>,
}

impl Inner {
    /// Remembers the document's authority and returns the view to publish.
    fn observe(&mut self, document: &SettingsDocument) -> Snapshot {
        let ui = document.authority();
        if let Some(authority) = &ui
            && !self.seen.iter().any(|seen| seen.revision == authority.revision)
        {
            if self.seen.len() == SEEN_CAPACITY {
                self.seen.pop_front();
            }
            self.seen.push_back(authority.clone());
        }
        let (state, endpoints) = match document {
            SettingsDocument::Missing { document, .. } => (DocumentState::Missing, Some(document.endpoints.clone())),
            SettingsDocument::Valid { document, .. } => (DocumentState::Valid, Some(document.endpoints.clone())),
            SettingsDocument::UiInvalid { endpoints, .. } => (DocumentState::UiInvalid, Some(endpoints.clone())),
            SettingsDocument::Corrupt { .. } => (DocumentState::Corrupt, None),
        };
        Snapshot { state, ui, endpoints }
    }

    fn seen_value(&self, revision: &RevisionToken) -> Option<CodePuppySettings> {
        self.seen.iter().find(|seen| seen.revision == *revision).map(|seen| seen.value.clone())
    }
}

struct Loaded {
    raw: RawReadOutcome,
    document: SettingsDocument,
}

/// The parent document split into what a commit may change.
enum Parent {
    Typed { ui: Box<CodePuppySettings>, revision: RevisionToken, sections: Sections },
    Raw { raw_ui: RawUiJson, revision: RevisionToken, sections: Sections },
    Corrupt { raw_bytes: Vec<u8> },
}

impl From<SettingsDocument> for Parent {
    fn from(document: SettingsDocument) -> Self {
        match document {
            SettingsDocument::Missing { document, revision } => {
                Self::Typed { ui: Box::new(document.ui), revision, sections: Sections::default() }
            }
            SettingsDocument::Valid { document, revision } => Self::Typed {
                ui: Box::new(document.ui),
                revision,
                sections: Sections {
                    desktop: document.desktop,
                    updater: document.updater,
                    endpoints: document.endpoints,
                },
            },
            SettingsDocument::UiInvalid { raw_ui_json, desktop, updater, endpoints, raw_revision } => Self::Raw {
                raw_ui: raw_ui_json,
                revision: raw_revision,
                sections: Sections { desktop, updater, endpoints },
            },
            SettingsDocument::Corrupt { raw_bytes } => Self::Corrupt { raw_bytes },
        }
    }
}

fn reject(
    code: SettingsWriteError,
    authoritative: Option<SettingsAuthority>,
    revision: Option<RevisionToken>,
) -> SettingsWriteResult {
    Err(SettingsWriteRejection { code, authoritative, revision, failure: None })
}

/// `read-failed`: the disk did not give the document.
fn unread(failure: StorageFailure) -> SettingsWriteResult {
    let (code, failure) = (SettingsWriteError::ReadFailed, Some(MutationFailure::definite(failure)));
    Err(SettingsWriteRejection { code, authoritative: None, revision: None, failure })
}

/// `write-failed`: the unusable document at `revision` could not be put aside, so it is not replaced.
fn not_kept(revision: RevisionToken, failure: StorageFailure) -> SettingsWriteResult {
    let (code, failure) = (SettingsWriteError::WriteFailed, Some(MutationFailure::definite(failure)));
    Err(SettingsWriteRejection { code, authoritative: None, revision: Some(revision), failure })
}

fn success(authority: SettingsAuthority, changed: bool) -> SettingsWriteResult {
    Ok(SettingsWriteSuccess { authority, changed })
}

/// A commit that is not known to be on the disk.
struct NotCommitted {
    /// What is stored now, when it could be read.
    persisted: Option<SettingsDocument>,
    /// What the disk said; `None` when it said nothing and holds something else.
    failure: Option<MutationFailure<StorageFailure>>,
}

/// `write-failed` with whatever the persisted document now says.
fn write_failed(NotCommitted { persisted, failure }: NotCommitted) -> SettingsWriteResult {
    let authoritative = persisted.as_ref().and_then(SettingsDocument::authority);
    let unusable = persisted.filter(|_| authoritative.is_none());
    let revision = unusable.map(|document| document.revision());
    Err(SettingsWriteRejection { code: SettingsWriteError::WriteFailed, authoritative, revision, failure })
}

/// Serial coordinator of one channel's settings document.
pub struct SettingsService<P> {
    ports: P,
    /// The serial queue: held for a whole operation, including its commit.
    inner: Mutex<Inner>,
    /// The latest published view; replaced, never mutated, and never held across I/O.
    published: Mutex<Arc<Snapshot>>,
}

impl<P> std::fmt::Debug for SettingsService<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsService").finish_non_exhaustive()
    }
}

impl<P: Ports> SettingsService<P> {
    pub fn new(ports: P) -> Self {
        Self {
            ports,
            inner: Mutex::new(Inner { seen: VecDeque::new(), made: BTreeMap::new() }),
            published: Mutex::new(Arc::new(Snapshot::unread())),
        }
    }

    /// The last published view; `Unread` until the first operation. Never waits for the queue.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot::clone(&self.shared_snapshot())
    }

    /// The last published view, shared. Never waits for the queue and never touches storage.
    pub fn shared_snapshot(&self) -> Arc<Snapshot> {
        // The slot only ever holds a complete value, so a poisoned lock still holds a good one.
        Arc::clone(&self.published.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking holder leaves no half-applied state: commits are atomic at the port.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn publish(&self, snapshot: Snapshot) {
        *self.published.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(snapshot);
    }

    fn load(&self, inner: &mut Inner) -> Result<Loaded, StorageFailure> {
        let raw = self.ports.read_document()?;
        let document = decode_settings_document(&raw);
        self.publish(inner.observe(&document));
        Ok(Loaded { raw, document })
    }

    /// Commits the next document and reads it back. `Ok` only when the persisted bytes are
    /// exactly the bytes written (hence the persisted revision is the intended one).
    fn commit(
        &self,
        inner: &mut Inner,
        ui: UiPayload<'_>,
        sections: &Sections,
    ) -> Result<SettingsDocument, NotCommitted> {
        let bytes =
            encode_settings_document(ui, sections).map_err(|_| NotCommitted { persisted: None, failure: None })?;
        let refused = self.ports.commit_document(&bytes).err();
        let Ok(persisted) = self.load(inner) else {
            // It was written, and nobody can look whether it is there.
            let unseen = || MutationFailure::Ambiguous {
                correlation_id: String::from("settings"),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            };
            return Err(NotCommitted { persisted: None, failure: Some(refused.unwrap_or_else(unseen)) });
        };
        if refused.is_none() && persisted.raw == RawReadOutcome::Bytes(bytes) {
            Ok(persisted.document)
        } else {
            Err(NotCommitted { persisted: Some(persisted.document), failure: refused })
        }
    }

    fn commit_ui(&self, inner: &mut Inner, ui: &CodePuppySettings, sections: &Sections) -> SettingsWriteResult {
        match self.commit(inner, UiPayload::Typed(ui), sections) {
            Ok(document) => match document.authority() {
                Some(authority) => success(authority, true),
                None => write_failed(NotCommitted { persisted: Some(document), failure: None }),
            },
            Err(not_committed) => write_failed(not_committed),
        }
    }

    /// Re-reads the document and publishes it.
    pub fn reload(&self) -> Result<Snapshot, DomainError> {
        let mut inner = self.lock();
        self.load(&mut inner).map(|_| self.snapshot()).map_err(DomainError::Unread)
    }

    /// The current UI preferences. Never writes, renames or repairs.
    pub fn read_ui(&self) -> Result<SettingsAuthority, SettingsReadError> {
        let mut inner = self.lock();
        let loaded = self.load(&mut inner).map_err(|_| SettingsReadError::ReadFailed)?;
        loaded
            .document
            .authority()
            .ok_or_else(|| SettingsReadError::AuthorityInvalid { revision: loaded.document.revision() })
    }

    /// Submits `candidate_ui` against `expected_revision`. A stale submission with its `base_ui`
    /// rebases when its changed fields do not conflict with the concurrent commit.
    pub fn submit_ui(
        &self,
        base_ui: Option<&CodePuppySettings>,
        expected_revision: &RevisionToken,
        candidate_ui: CodePuppySettings,
    ) -> SettingsWriteResult {
        let Ok(candidate) = checked_ui(candidate_ui) else {
            return reject(SettingsWriteError::InvalidInput, None, None);
        };
        let mut inner = self.lock();
        let current = match self.load(&mut inner) {
            Ok(loaded) => loaded.document,
            Err(failure) => return unread(failure),
        };
        let (ui, revision, sections) = match Parent::from(current) {
            Parent::Typed { ui, revision, sections } => (*ui, revision, sections),
            // Only an explicit repair may replace an invalid or corrupt authority.
            Parent::Raw { revision, .. } => return reject(SettingsWriteError::ReadFailed, None, Some(revision)),
            Parent::Corrupt { raw_bytes } => {
                return reject(SettingsWriteError::ReadFailed, None, Some(revision_of(&raw_bytes)));
            }
        };
        let authority = SettingsAuthority { value: ui.clone(), revision: revision.clone() };
        if candidate == ui {
            return success(authority, false);
        }
        let next = if revision == *expected_revision {
            candidate
        } else {
            let merged = base_ui
                .filter(|base| ui_revision(base) == *expected_revision)
                .and_then(|base| rebase(base, &candidate, &ui))
                .filter(|merged| validate_ui(merged).is_ok());
            match merged {
                Some(merged) => merged,
                None => return reject(SettingsWriteError::RevisionConflict, Some(authority), Some(revision)),
            }
        };
        if next == ui {
            return success(authority, false);
        }
        self.commit_ui(&mut inner, &next, &sections)
    }

    /// Edits the preferences a window shows and submits them against the revision it shows. `edit`
    /// returns whether it could make the change; one it could not make is refused as input. Without a value
    /// that was read there is nothing to edit, and the refusal says why there is none.
    pub fn edit_ui(
        &self,
        base: Option<&SettingsAuthority>,
        edit: impl FnOnce(&mut CodePuppySettings) -> bool,
    ) -> SettingsWriteResult {
        let Some(base) = base else {
            return match self.load(&mut self.lock()) {
                Ok(Loaded { document, .. }) => {
                    let unusable = document.authority().is_none().then(|| document.revision());
                    reject(SettingsWriteError::ReadFailed, None, unusable)
                }
                Err(failure) => unread(failure),
            };
        };
        let mut candidate = base.value.clone();
        if !edit(&mut candidate) {
            return reject(SettingsWriteError::InvalidInput, None, None);
        }
        self.submit_ui(Some(&base.value), &base.revision, candidate)
    }

    /// The settings for a change of `window`, which was `shown` them.
    pub const fn shown_to(&self, window: WindowId, shown: Option<SettingsAuthority>) -> ShownTo<'_, P> {
        ShownTo { service: self, window, shown }
    }

    /// Background requesters change only their own fields; `v`, `endpoints` and `ui` are
    /// carried over, an invalid `ui` byte-exact.
    fn patch_sections(&self, edit: impl FnOnce(&mut Sections)) -> Result<Snapshot, DomainError> {
        let mut inner = self.lock();
        let current = self.load(&mut inner).map_err(DomainError::Unread)?;
        let (owned_ui, mut sections) = match Parent::from(current.document) {
            Parent::Typed { ui, sections, .. } => (Ok(*ui), sections),
            Parent::Raw { raw_ui, sections, .. } => (Err(raw_ui), sections),
            Parent::Corrupt { .. } => return Err(DomainError::DocumentCorrupt),
        };
        let before = sections.clone();
        edit(&mut sections);
        if sections == before {
            return Ok(self.snapshot());
        }
        let payload = match &owned_ui {
            Ok(ui) => UiPayload::Typed(ui),
            Err(raw) => UiPayload::Raw(raw),
        };
        match self.commit(&mut inner, payload, &sections) {
            Ok(_) => Ok(self.snapshot()),
            Err(NotCommitted { failure: Some(failure), .. }) => Err(DomainError::Unwritten(failure)),
            Err(NotCommitted { failure: None, .. }) => Err(DomainError::Write(SettingsWriteError::WriteFailed)),
        }
    }

    /// Window requester: pinch zoom.
    pub fn patch_desktop_window(&self, pinch_zoom_enabled: Option<bool>) -> Result<Snapshot, DomainError> {
        self.patch_sections(|sections| sections.desktop.pinch_zoom_enabled = pinch_zoom_enabled)
    }

    /// Server requester: default server URL.
    pub fn patch_desktop_server(&self, default_server_url: Option<String>) -> Result<Snapshot, DomainError> {
        self.patch_sections(|sections| sections.desktop.default_server_url = default_server_url)
    }

    /// WSL requester: configured WSL servers.
    pub fn patch_desktop_wsl(&self, wsl_servers: Option<Vec<WslServerConfigV1>>) -> Result<Snapshot, DomainError> {
        self.patch_sections(|sections| sections.desktop.wsl_servers = wsl_servers)
    }

    /// Background updater: its persistent state.
    pub fn patch_updater(&self, updater: UpdaterPersistentStateV1) -> Result<Snapshot, DomainError> {
        self.patch_sections(|sections| sections.updater = updater)
    }

    /// One `desktop` field; its siblings are carried over as stored.
    pub fn patch_desktop_field(&self, patch: DesktopFieldPatch) -> Result<Snapshot, DomainError> {
        match patch {
            DesktopFieldPatch::DefaultServerUrl(url) => self.patch_desktop_server(url),
            DesktopFieldPatch::WslServers(servers) => {
                self.patch_desktop_wsl(if servers.is_empty() { None } else { Some(servers) })
            }
            DesktopFieldPatch::PinchZoomEnabled(enabled) => self.patch_desktop_window(enabled),
        }
    }

    /// Explicit repair. An invalid or corrupt document is first preserved through
    /// [`Ports::quarantine_corrupt`], then replaced by a valid document whose `ui` is
    /// `replacement_ui` (or the defaults); usable sections are kept. On a healthy document it
    /// replaces `ui` with `replacement_ui`, or does nothing without one.
    pub fn repair(&self, replacement_ui: Option<CodePuppySettings>) -> SettingsWriteResult {
        let Ok(replacement) = replacement_ui.map(checked_ui).transpose() else {
            return reject(SettingsWriteError::InvalidInput, None, None);
        };
        let mut inner = self.lock();
        let Loaded { raw, document } = match self.load(&mut inner) {
            Ok(loaded) => loaded,
            Err(failure) => return unread(failure),
        };
        let (ui, sections) = match Parent::from(document) {
            Parent::Typed { ui, revision, sections } => match replacement {
                Some(next) if next != *ui => (next, sections),
                _ => return success(SettingsAuthority { value: *ui, revision }, false),
            },
            Parent::Raw { revision, sections, .. } => {
                let RawReadOutcome::Bytes(bytes) = &raw else {
                    return reject(SettingsWriteError::ReadFailed, None, Some(revision));
                };
                if let Err(failure) = self.ports.quarantine_corrupt(bytes) {
                    return not_kept(revision, failure);
                }
                (replacement.unwrap_or_default(), sections)
            }
            Parent::Corrupt { raw_bytes } => {
                if let Err(failure) = self.ports.quarantine_corrupt(&raw_bytes) {
                    return not_kept(revision_of(&raw_bytes), failure);
                }
                (replacement.unwrap_or_default(), Sections::default())
            }
        };
        self.commit_ui(&mut inner, &ui, &sections)
    }

    /// Runs one queued command and returns the published snapshot.
    pub fn handle(&self, command: Command) -> Result<Snapshot, DomainError> {
        match command {
            Command::Reload => self.reload(),
            Command::SubmitUi { expected, value } => {
                // The revision names the value the window edited; it is the rebase base.
                let base = self.lock().seen_value(&expected);
                self.submit_ui(base.as_ref(), &expected, *value).map(|_| self.snapshot()).map_err(DomainError::from)
            }
            Command::PatchDesktop(patch) => self.patch_sections(|sections| {
                // Each present field replaces its requester's field; absent fields are kept.
                let desktop = &mut sections.desktop;
                if patch.default_server_url.is_some() {
                    desktop.default_server_url = patch.default_server_url;
                }
                if patch.wsl_servers.is_some() {
                    desktop.wsl_servers = patch.wsl_servers;
                }
                if patch.pinch_zoom_enabled.is_some() {
                    desktop.pinch_zoom_enabled = patch.pinch_zoom_enabled;
                }
            }),
            Command::PatchDesktopField(patch) => self.patch_desktop_field(patch),
            Command::PatchUpdater(updater) => self.patch_updater(updater),
        }
    }
}

impl<P: Ports> ShownTo<'_, P> {
    fn named(&self) -> Option<RevisionToken> {
        self.shown.as_ref().map(|shown| shown.revision.clone())
    }

    /// What the change is made to: what the window was shown. Until it is shown its own last change that is what this
    /// made, so of two changes of the same setting the later one holds. What it was shown may be what is stored once
    /// more, as after a clear: then that change is gone. A window that showed the defaults, of a document that is whole
    /// by now, changes what is stored.
    fn base(&self) -> Option<SettingsAuthority> {
        let (named, stored) = (self.named(), self.service.shared_snapshot().ui.clone());
        let is_stored = stored.as_ref().map(|stored| &stored.revision) == named.as_ref();
        let inner = self.service.lock();
        let made = inner.made.get(&self.window).filter(|(over, _)| !is_stored && *over == named);
        made.map(|(_, made)| made.clone()).or_else(|| self.shown.clone()).or(stored)
    }

    fn made(self, result: SettingsWriteResult) -> SettingsWriteResult {
        if let Ok(success) = &result {
            self.service.lock().made.insert(self.window, (self.named(), success.authority.clone()));
        }
        result
    }

    /// [`SettingsService::edit_ui`] of what the window sees.
    pub fn edit_ui(self, edit: impl FnOnce(&mut CodePuppySettings) -> bool) -> SettingsWriteResult {
        let edited = self.service.edit_ui(self.base().as_ref(), edit);
        self.made(edited)
    }

    /// [`SettingsService::repair`], pressed in the window.
    pub fn repair(self, replacement_ui: Option<CodePuppySettings>) -> SettingsWriteResult {
        let repaired = self.service.repair(replacement_ui);
        self.made(repaired)
    }
}

#[cfg(test)]
mod tests;
