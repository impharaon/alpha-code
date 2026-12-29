//! The single serial writer of the settings document (writer `settings-merge`, design §4.7).
//!
//! Every operation holds the queue for its whole read–modify–write–verify cycle: it re-reads
//! the parent document, changes only what its requester owns, commits atomically, then reads
//! the persisted bytes back. Reads never repair; an invalid or corrupt authority is replaced
//! only by the repair a user asks for ([`SettingsService::repair`]), or by the first change they
//! make to the defaults a window shows in its place ([`ShownTo::edit_ui`]).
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
    SettingsWriteSuccess,
};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

use crate::document::{
    Sections, SettingsDocument, UiPayload, decode_settings_document, encode_settings_document, ui_revision,
};
use crate::merge::rebase;
use crate::sha256::revision_of;
use crate::validate::{checked_ui, validate_ui};
use crate::{Command, DocumentState, DomainError, Ports, Snapshot};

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
    /// The revision of the published document, where that is damaged: the windows say so, and show the defaults.
    damaged: Option<RevisionToken>,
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
        self.damaged = ui.is_none().then(|| document.revision());
        if let Some(authority) = &ui {
            if !self.seen.iter().any(|seen| seen.revision == authority.revision) {
                if self.seen.len() == SEEN_CAPACITY {
                    self.seen.pop_front();
                }
                self.seen.push_back(authority.clone());
            }
        } else {
            self.made.clear();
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
    Damaged(Damaged),
}

/// A document no preferences can be read from.
struct Damaged {
    /// All of it.
    bytes: Vec<u8>,
    revision: RevisionToken,
    /// What can be read of the rest.
    sections: Sections,
}

impl From<Loaded> for Parent {
    fn from(Loaded { raw, document }: Loaded) -> Self {
        let bytes = match raw {
            RawReadOutcome::Bytes(bytes) => bytes,
            RawReadOutcome::Missing => Vec::new(),
        };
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
            SettingsDocument::UiInvalid { desktop, updater, endpoints, raw_revision: revision, .. } => {
                Self::Damaged(Damaged { bytes, revision, sections: Sections { desktop, updater, endpoints } })
            }
            SettingsDocument::Corrupt { raw_bytes } => {
                let revision = revision_of(&raw_bytes);
                Self::Damaged(Damaged { bytes: raw_bytes, revision, sections: Sections::default() })
            }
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
            inner: Mutex::new(Inner { seen: VecDeque::new(), made: BTreeMap::new(), damaged: None }),
            published: Mutex::new(Arc::new(Snapshot::unread())),
        }
    }

    /// The last published view; `Unread` until the first operation, and after one that could not read the document.
    /// Never waits for the queue.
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

    /// Reads the document and publishes it. One that cannot be read is published as unread, with what is known of it.
    fn load(&self, inner: &mut Inner) -> Result<Loaded, StorageFailure> {
        let raw = self.ports.read_document().inspect_err(|_| {
            inner.damaged = None;
            self.publish(Snapshot { state: DocumentState::Unread, ..self.snapshot() });
        })?;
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

    fn commit_typed(
        &self,
        inner: &mut Inner,
        current: CodePuppySettings,
        revision: RevisionToken,
        sections: &Sections,
        expected: Option<(&RevisionToken, Option<&CodePuppySettings>)>,
        candidate: CodePuppySettings,
    ) -> SettingsWriteResult {
        let authority = SettingsAuthority { value: current.clone(), revision: revision.clone() };
        if candidate == current {
            return success(authority, false);
        }
        let next = match expected {
            None => candidate,
            Some((expected, _)) if revision == *expected => candidate,
            Some((expected, base_ui)) => {
                let merged = base_ui
                    .filter(|base| ui_revision(base) == *expected)
                    .and_then(|base| rebase(base, &candidate, &current))
                    .filter(|merged| validate_ui(merged).is_ok());
                match merged {
                    Some(merged) => merged,
                    None => return reject(SettingsWriteError::RevisionConflict, Some(authority), Some(revision)),
                }
            }
        };
        if next == current {
            return success(authority, false);
        }
        self.commit_ui(inner, &next, sections)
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
        match self.load(&mut inner).map(Parent::from) {
            Ok(Parent::Typed { ui, revision, sections }) => {
                self.commit_typed(&mut inner, *ui, revision, &sections, Some((expected_revision, base_ui)), candidate)
            }
            // Only a repair may replace an invalid or corrupt authority.
            Ok(Parent::Damaged(Damaged { revision, .. })) => {
                reject(SettingsWriteError::ReadFailed, None, Some(revision))
            }
            Err(failure) => unread(failure),
        }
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

    /// Explicit repair. An invalid or corrupt document is first preserved through
    /// [`Ports::quarantine_corrupt`], then replaced by a valid document whose `ui` is
    /// `replacement_ui` (or the defaults); usable sections are kept. On a healthy document it
    /// replaces `ui` with `replacement_ui`, or does nothing without one.
    pub fn repair(&self, replacement_ui: Option<CodePuppySettings>) -> SettingsWriteResult {
        let Ok(replacement) = replacement_ui.map(checked_ui).transpose() else {
            return reject(SettingsWriteError::InvalidInput, None, None);
        };
        let mut inner = self.lock();
        match self.load(&mut inner).map(Parent::from) {
            Ok(Parent::Typed { ui, revision, sections }) => match replacement {
                Some(next) if next != *ui => self.commit_ui(&mut inner, &next, &sections),
                _ => success(SettingsAuthority { value: *ui, revision }, false),
            },
            Ok(Parent::Damaged(damaged)) => self.replace(&mut inner, damaged, &replacement.unwrap_or_default()),
            Err(failure) => unread(failure),
        }
    }

    /// Puts `ui` in the place of preferences nothing can be read from, once the document is kept as it is.
    fn replace(&self, inner: &mut Inner, damaged: Damaged, ui: &CodePuppySettings) -> SettingsWriteResult {
        let Damaged { bytes, revision, sections } = damaged;
        match self.ports.quarantine_corrupt(&bytes) {
            Ok(()) => self.commit_ui(inner, ui, &sections),
            Err(failure) => not_kept(revision, failure),
        }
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
        }
    }
}

impl<P: Ports> ShownTo<'_, P> {
    fn named(&self) -> Option<RevisionToken> {
        self.shown.as_ref().map(|shown| shown.revision.clone())
    }

    fn made(self, result: SettingsWriteResult) -> SettingsWriteResult {
        if let Ok(success) = &result {
            self.service.lock().made.insert(self.window, (self.named(), success.authority.clone()));
        }
        result
    }

    /// Edits what the window sees under the service lock against what is on disk now.
    ///
    /// - Where the window says that the document is damaged and shows the defaults, the edit of these is the repair
    ///   ([`SettingsService::repair`]): the user was told, and what they see from now on is kept.
    /// - If the document was damaged since, or in another way, refuses without overwriting: nobody was told that what
    ///   is in it goes. The window says so from now on.
    /// - If the window still showed a damaged view (`shown` is `None`) while the user already mended the file on disk,
    ///   applies `edit` on top of the freshly loaded disk preferences and keeps every mended field.
    /// - Otherwise rebases from the window's own unshown previous edit (or `shown`) so rapid sequential presses from
    ///   one window chain cleanly without losing concurrent edits.
    pub fn edit_ui(self, edit: impl FnOnce(&mut CodePuppySettings) -> bool) -> SettingsWriteResult {
        let mut inner = self.service.lock();
        let said_damaged = inner.damaged.clone().filter(|_| self.shown.is_none());
        let named = self.named();
        let edited = |mut ui: CodePuppySettings| edit(&mut ui).then_some(ui).and_then(|ui| checked_ui(ui).ok());
        let invalid = || reject(SettingsWriteError::InvalidInput, None, None);
        let result = match self.service.load(&mut inner).map(Parent::from) {
            Ok(Parent::Typed { ui, revision, sections }) => {
                let is_stored = Some(&revision) == named.as_ref();
                let base = inner
                    .made
                    .get(&self.window)
                    .filter(|(over, _)| !is_stored && *over == named)
                    .map(|(_, made)| made.clone())
                    .or_else(|| self.shown.clone());
                let seen = base.as_ref().map_or(&*ui, |base| &base.value).clone();
                let Some(candidate) = edited(seen) else { return invalid() };
                let expected = base.as_ref().map(|base| (&base.revision, Some(&base.value)));
                self.service.commit_typed(&mut inner, *ui, revision, &sections, expected, candidate)
            }
            Ok(Parent::Damaged(damaged)) if said_damaged.as_ref() == Some(&damaged.revision) => {
                let Some(ui) = edited(CodePuppySettings::default()) else { return invalid() };
                self.service.replace(&mut inner, damaged, &ui)
            }
            Ok(Parent::Damaged(Damaged { revision, .. })) => {
                return reject(SettingsWriteError::ReadFailed, None, Some(revision));
            }
            Err(failure) => return unread(failure),
        };
        if let Ok(success) = &result {
            inner.made.insert(self.window, (named, success.authority.clone()));
        }
        result
    }

    /// [`SettingsService::repair`], pressed in the window.
    pub fn repair(self, replacement_ui: Option<CodePuppySettings>) -> SettingsWriteResult {
        let repaired = self.service.repair(replacement_ui);
        self.made(repaired)
    }
}

#[cfg(test)]
mod tests;
