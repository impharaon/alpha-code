//! The approval decision journal: the permissions domain's write-ahead record of each request's
//! decision (`once` approvals and rejections alike), so a decision whose engine reply was not confirmed
//! keeps its original [`DecisionId`] across an application restart and only that decision can be
//! replayed. One owner-only JSON document in the fence directory, replaced atomically on every change.
//!
//! A journal this build cannot read is reported and never overwritten: a write over it would silently
//! forget the decisions it holds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::{ApprovalRequestId, ApprovalScope, DecisionId, PermissionFingerprint};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use serde::{Deserialize, Serialize};

use crate::io::{WriteHardening, read_raw, write_durable};

/// The journal's file inside the fence directory.
const DECISIONS_FILE: &str = "decisions.json";
/// `v` of the journal this build reads and writes.
const JOURNAL_VERSION: u32 = 1;

/// What the user decided.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PersistedDecisionKind {
    /// Approved, reaching as far as `scope`.
    Allow {
        scope: ApprovalScope,
    },
    Reject,
}

/// Where the decision's engine reply stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PersistedDecisionState {
    /// Recorded before the reply was sent; the reply may or may not have reached the engine.
    AwaitingReconciliation,
    /// The engine confirmed the reply.
    Settled {
        #[serde(rename = "decidedAt")]
        decided_at: UtcTimestamp,
    },
}

/// One request's decision as journaled.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersistedDecisionRecord {
    /// Minted once per user decision; a replay after restart reuses it.
    pub decision_id: DecisionId,
    #[serde(rename = "decision")]
    pub kind: PersistedDecisionKind,
    /// The facts the user was shown.
    pub fingerprint: PermissionFingerprint,
    /// The account epoch, engine generation and workspace the decision was made under.
    pub fence: EpochFence,
    pub state: PersistedDecisionState,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalDocument {
    v: u32,
    decisions: BTreeMap<ApprovalRequestId, PersistedDecisionRecord>,
}

/// Why the journal could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DecisionJournalError {
    #[error(transparent)]
    Storage(StorageFailure),
    /// Not a journal this build reads (corrupt, or written by a newer build).
    #[error("the approval decision journal cannot be read by this build")]
    Unreadable,
}

/// The approval decision journal of one data root. Clones share one lock, so each change reads and
/// replaces the document without another change of this process in between.
#[derive(Clone)]
pub struct ApprovalDecisionJournalStore {
    path: PathBuf,
    hardening: Arc<dyn WriteHardening>,
    lock: Arc<Mutex<()>>,
}

impl std::fmt::Debug for ApprovalDecisionJournalStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApprovalDecisionJournalStore").field("path", &self.path).finish_non_exhaustive()
    }
}

impl ApprovalDecisionJournalStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self { path: layout.path(LayoutKey::Fence).join(DECISIONS_FILE), hardening, lock: Arc::new(Mutex::new(())) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn decode(&self) -> Result<BTreeMap<ApprovalRequestId, PersistedDecisionRecord>, DecisionJournalError> {
        match read_raw(&self.path).map_err(DecisionJournalError::Storage)? {
            RawReadOutcome::Missing => Ok(BTreeMap::new()),
            RawReadOutcome::Bytes(bytes) => match serde_json::from_slice::<JournalDocument>(&bytes) {
                Ok(document) if document.v == JOURNAL_VERSION => Ok(document.decisions),
                _ => Err(DecisionJournalError::Unreadable),
            },
        }
    }

    /// Every journaled decision, by request. A missing journal holds none; reading creates nothing.
    pub fn load(&self) -> Result<BTreeMap<ApprovalRequestId, PersistedDecisionRecord>, DecisionJournalError> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.decode()
    }

    /// Reads the journal, applies `change` and replaces it, all under the lock. A journal that cannot be
    /// read is left untouched.
    fn change(
        &self,
        change: impl FnOnce(&mut BTreeMap<ApprovalRequestId, PersistedDecisionRecord>) -> bool,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut decisions = self.decode().map_err(|error| {
            MutationFailure::definite(match error {
                DecisionJournalError::Storage(failure) => failure,
                DecisionJournalError::Unreadable => StorageFailure::Other,
            })
        })?;
        if !change(&mut decisions) {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&JournalDocument { v: JOURNAL_VERSION, decisions })
            .map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        write_durable(&self.path, &bytes, Confidentiality::OwnerOnly, self.hardening.as_ref())
    }

    /// Durably records `request`'s decision, replacing any earlier record of the request.
    pub fn record(
        &self,
        request: &ApprovalRequestId,
        record: &PersistedDecisionRecord,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        self.change(|decisions| decisions.insert(request.clone(), record.clone()).as_ref() != Some(record))
    }

    /// Forgets `request`'s decision (the engine refused the reply, or the request ended). Forgetting a
    /// decision that is not journaled writes nothing.
    pub fn clear(&self, request: &ApprovalRequestId) -> Result<(), MutationFailure<StorageFailure>> {
        self.change(|decisions| decisions.remove(request).is_some())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, ProjectId, WorkspaceId};
    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;
    use crate::test_support::root;

    const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_766_275_200_000);

    fn fence() -> EpochFence {
        EpochFence {
            account_epoch: AccountEpoch::new(3),
            engine_generation: EngineGeneration::new(7),
            workspace_id: Some(WorkspaceId::new("ws-1").unwrap()),
        }
    }

    fn record(decision: &str, kind: PersistedDecisionKind) -> PersistedDecisionRecord {
        PersistedDecisionRecord {
            decision_id: DecisionId::new(decision).unwrap(),
            kind,
            fingerprint: PermissionFingerprint::new(Sha256Digest::from_bytes([9; 32])),
            fence: fence(),
            state: PersistedDecisionState::AwaitingReconciliation,
        }
    }

    #[test]
    fn unconfirmed_once_and_reject_decisions_keep_their_ids_across_a_restart() {
        let (root, layout, hardening) = root("decision-journal");
        let journal = ApprovalDecisionJournalStore::new(&layout, hardening.clone());
        assert_eq!(journal.load(), Ok(BTreeMap::new()));
        assert!(!root.0.exists(), "a read creates nothing");
        assert_eq!(journal.path(), root.0.join("state").join("fence").join("decisions.json"));

        let once = ApprovalRequestId::new("req-once").unwrap();
        let reject = ApprovalRequestId::new("req-reject").unwrap();
        let always = ApprovalRequestId::new("req-always").unwrap();
        let allow_once = record("dec-1", PersistedDecisionKind::Allow { scope: ApprovalScope::Once });
        let rejected = record("dec-2", PersistedDecisionKind::Reject);
        let project = PersistedDecisionKind::Allow {
            scope: ApprovalScope::Project {
                project_id: ProjectId::new("project-7f").unwrap(),
                workspace_key: String::from("ws-key"),
            },
        };
        journal.record(&once, &allow_once).unwrap();
        journal.record(&reject, &rejected).unwrap();
        journal.record(&always, &record("dec-3", project)).unwrap();

        // A new process opens the same journal and sees exactly what was decided, under the same ids.
        let restarted = ApprovalDecisionJournalStore::new(&layout, hardening.clone());
        let loaded = restarted.load().unwrap();
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[&once], allow_once);
        assert_eq!(loaded[&reject], rejected);
        assert_eq!(loaded[&reject].decision_id.as_str(), "dec-2");

        // Settling keeps the decision; clearing forgets it; clearing again writes nothing.
        let settled =
            PersistedDecisionRecord { state: PersistedDecisionState::Settled { decided_at: AT }, ..allow_once };
        restarted.record(&once, &settled).unwrap();
        restarted.clear(&reject).unwrap();
        let writes = hardening.restricted();
        restarted.clear(&reject).unwrap();
        restarted.record(&once, &settled).unwrap();
        assert_eq!(hardening.restricted(), writes, "an unchanged journal is not rewritten");
        let loaded = journal.load().unwrap();
        assert_eq!(loaded.keys().cloned().collect::<Vec<_>>(), vec![always, once.clone()]);
        assert_eq!(loaded[&once].state, PersistedDecisionState::Settled { decided_at: AT });
    }

    #[test]
    fn a_journal_this_build_cannot_read_is_reported_and_never_overwritten() {
        let (_root, layout, hardening) = root("decision-journal-unreadable");
        let journal = ApprovalDecisionJournalStore::new(&layout, hardening);
        let request = ApprovalRequestId::new("req-1").unwrap();
        journal.record(&request, &record("dec-1", PersistedDecisionKind::Reject)).unwrap();
        for unreadable in [&b"{not json"[..], br#"{"v":2,"decisions":{}}"#, br#"{"v":1,"decisions":{},"extra":1}"#] {
            std::fs::write(journal.path(), unreadable).unwrap();
            assert_eq!(journal.load(), Err(DecisionJournalError::Unreadable));
            assert_eq!(
                journal.record(&request, &record("dec-2", PersistedDecisionKind::Reject)),
                Err(MutationFailure::definite(StorageFailure::Other))
            );
            assert_eq!(journal.clear(&request), Err(MutationFailure::definite(StorageFailure::Other)));
            assert_eq!(std::fs::read(journal.path()).unwrap(), unreadable, "the unreadable journal is kept as is");
        }
    }
}
