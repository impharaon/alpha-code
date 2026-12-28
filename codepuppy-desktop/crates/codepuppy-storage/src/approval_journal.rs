//! The approval decision journal: the permissions domain's one record of what the user answered that nobody confirmed
//! yet, together with what each answer writes for good. It says so before any of that is written, and until the engine
//! took the answer or all of it is taken back, whichever run of the application sees to that; an answer that is given
//! again keeps its id. One owner-only JSON document in the fence directory, always written whole.
//!
//! What cannot be read of it is no word that nothing is owed: it is never written over, it is looked at again if that can
//! help, and what is decided meanwhile goes to a further file beside it (`kept`).

use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{StorageFailure, Unread};
use codepuppy_permissions::{DecisionsOnDisk, UnconfirmedDecisions};
use serde::{Deserialize, Serialize};

use crate::io::WriteHardening;
use crate::kept::WholeDocument;

/// The journal's file inside the fence directory.
const DECISIONS_FILE: &str = "decisions.json";
/// `v` of the journal this build reads and writes.
const JOURNAL_VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalDocument {
    v: u32,
    decisions: UnconfirmedDecisions,
}

fn open(bytes: &[u8]) -> Result<UnconfirmedDecisions, StorageFailure> {
    let document = serde_json::from_slice::<JournalDocument>(bytes).ok();
    let known = document.filter(|document| document.v == JOURNAL_VERSION);
    known.map(|document| document.decisions).ok_or(StorageFailure::Unreadable)
}

/// What is known of the document.
#[derive(Debug, Default)]
struct Known {
    /// What it says for certain, in one piece.
    says: Option<UnconfirmedDecisions>,
    /// What of it could not be read; `None` while nobody knows which files there are, and until then nothing is written.
    unread: Option<Unread>,
}

/// The approval decision journal of one data root. Clones share what is known of the document, so none of them writes
/// while another does.
#[derive(Clone, Debug)]
pub struct ApprovalDecisionJournalStore {
    document: WholeDocument,
    known: Arc<Mutex<Known>>,
}

impl ApprovalDecisionJournalStore {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        let document = WholeDocument::new(layout.path(LayoutKey::Fence).join(DECISIONS_FILE), hardening);
        Self { document, known: Arc::default() }
    }

    /// A run begins, or the data root was emptied: nothing is known any more of what the disk has.
    pub fn begins(&self) {
        *self.known.lock().unwrap_or_else(PoisonError::into_inner) = Known::default();
    }

    /// The decisions nobody confirmed yet, but for what an earlier look read.
    pub fn look(&self) -> DecisionsOnDisk {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let found = self.document.look(known.unread.as_ref(), open);
        let is_first = known.unread.is_none();
        known.says = match &found.documents[..] {
            [] if is_first => found.unread.as_ref().map(|_| UnconfirmedDecisions::new()),
            [] => known.says.take(),
            [(_, all)] if is_first => Some(all.clone()),
            _ => None,
        };
        known.unread = found.unread.or_else(|| known.unread.take());
        let mut read = UnconfirmedDecisions::new();
        // The later one is right, and comes first.
        for (request, decision) in found.documents.into_iter().flat_map(|(_, decisions)| decisions) {
            read.entry(request).or_insert(decision);
        }
        DecisionsOnDisk { read, is_closed: found.closed.is_some() }
    }

    /// Puts `decisions` in the place of all that was read of it, in one write. Nothing is written when it says that
    /// already.
    pub fn record(&self, decisions: &UnconfirmedDecisions) -> Result<(), MutationFailure<StorageFailure>> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(unread) = known.unread.clone() else { return Err(MutationFailure::definite(StorageFailure::Other)) };
        if known.says.as_ref() == Some(decisions) {
            return Ok(());
        }
        // Until this is written, nobody knows what it says.
        known.says = None;
        let document = JournalDocument { v: JOURNAL_VERSION, decisions: decisions.clone() };
        let bytes = serde_json::to_vec(&document).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.document.commit(&unread, &bytes)?;
        known.says = Some(document.decisions);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{
        AccountEpoch, AccountId, ApprovalRequestId, ApprovalScope, CanonicalDirectory, DecisionId, EngineGeneration,
        PermissionFingerprint, ProjectId, WorkspaceId,
    };
    use codepuppy_contracts::primitives::{EpochFence, Sha256Digest, UtcTimestamp};
    use codepuppy_permissions::egress_documents::{EgressSite, EgressSitesDocument};
    use codepuppy_permissions::partitions::{account_partition, partitions_of};
    use codepuppy_permissions::press::Needed;
    use codepuppy_permissions::rules::{CapabilityGrant, CapabilityRulesDocument, SHELL_ACTION, SavedAt};
    use codepuppy_permissions::tool_policy::{
        KnownRule, ToolPolicyRecord, ToolPolicySelector, ToolPolicyState, ToolRuleChange, ToolRulePlace, ToolRules,
    };
    use codepuppy_permissions::{Decision, PolicyWriteDelta, UnconfirmedDecision};

    use super::*;
    use crate::test_support::root;

    const AT: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_766_275_200_000);

    fn request(id: &str) -> ApprovalRequestId {
        ApprovalRequestId::new(id).unwrap()
    }

    fn unconfirmed(id: &str, allows: Option<ApprovalScope>, written: PolicyWriteDelta) -> UnconfirmedDecision {
        let fence = EpochFence {
            account_epoch: AccountEpoch::new(3),
            engine_generation: EngineGeneration::new(7),
            workspace_id: Some(WorkspaceId::new("ws-1").unwrap()),
        };
        let fingerprint = PermissionFingerprint::new(Sha256Digest::from_bytes([9; 32]));
        let decision = Decision { id: DecisionId::new(id).unwrap(), allows, fingerprint, fence };
        UnconfirmedDecision::new(decision, written)
    }

    /// A tool the user had switched off.
    struct Off(ToolPolicyRecord);

    impl ToolRules for Off {
        fn rule(&self, _: &ToolRulePlace, _: &ToolPolicySelector) -> Result<KnownRule, StorageFailure> {
            Ok(KnownRule::Is(self.0.clone()))
        }

        fn set(
            &self,
            _: &ToolRulePlace,
            _: &ToolPolicySelector,
            _: Option<&ToolPolicyRecord>,
            _: bool,
        ) -> Result<(), MutationFailure<StorageFailure>> {
            Ok(())
        }
    }

    /// One of everything an answer writes for good.
    fn everything() -> PolicyWriteDelta {
        let account = AccountId::new("usr_1").unwrap();
        let project = ApprovalScope::Project {
            project_id: ProjectId::new("prj_1").unwrap(),
            workspace_key: String::from("ws-1"),
        };
        let partitions = partitions_of(&project, Some(&account), Some(ProjectId::new("eng_1").unwrap()));
        let at = SavedAt::from_utc(AT);
        let grant = CapabilityGrant {
            action: SHELL_ACTION.to_owned(),
            resource: String::from("cargo check"),
            exact: true,
            saved_at: at.clone(),
        };
        let capability_rules = CapabilityRulesDocument::default().needs(&partitions, &[grant.into()]).unwrap();
        let sites = EgressSitesDocument::default().needs(EgressSite::of("api.example.com").unwrap(), at);
        let about = ToolPolicySelector::Tool { canonical: String::from("mcp:github:create_issue") };
        let rule = |state| ToolPolicyRecord::new(about.clone(), state, None).unwrap();
        let place = ToolRulePlace {
            account: account_partition(Some(&account)),
            directory: Some(CanonicalDirectory::new("/work/repo").unwrap()),
            is_everywhere: false,
        };
        let change = ToolRuleChange::plan(&Off(rule(ToolPolicyState::Disabled)), place, rule(ToolPolicyState::Ask));
        let tool_rules = Needed::from(change.unwrap());
        PolicyWriteDelta { capability_rules, sites, tool_rules }
    }

    /// What an answer writes for good and that nobody confirmed it is one record: another run reads both, or neither.
    #[test]
    fn what_was_answered_and_what_it_writes_are_there_for_the_next_run_until_they_are_settled() {
        let (root, layout, hardening) = root("decision-journal");
        let journal = ApprovalDecisionJournalStore::new(&layout, hardening.clone());
        assert_eq!(journal.look(), DecisionsOnDisk::default());
        journal.record(&UnconfirmedDecisions::new()).unwrap();
        assert!(!root.0.exists(), "reading creates nothing, and nothing is not written");

        let (once, no, always) = (request("req-once"), request("req-reject"), request("req-always"));
        let made = [
            (once.clone(), unconfirmed("dec-1", Some(ApprovalScope::Once), PolicyWriteDelta::default())),
            (no, unconfirmed("dec-2", None, PolicyWriteDelta::default())),
            (always.clone(), unconfirmed("dec-3", Some(ApprovalScope::User), everything())),
        ];
        let mut made = UnconfirmedDecisions::from(made);
        made.get_mut(&always).unwrap().is_carried_out = true;
        journal.record(&made).unwrap();
        assert!(root.0.join("state").join("fence").join("decisions.json").is_file());
        let writes = hardening.restricted();
        let next_run = ApprovalDecisionJournalStore::new(&layout, hardening.clone());
        assert_eq!(next_run.look().read, made);
        assert_eq!(next_run.look().read, UnconfirmedDecisions::new(), "it was read");
        next_run.record(&made).unwrap();
        assert_eq!(hardening.restricted(), writes, "it says so already");

        made.remove(&once);
        next_run.clone().record(&made).unwrap();
        assert_eq!(ApprovalDecisionJournalStore::new(&layout, hardening).look().read, made);
    }

    /// The disk fails: what it did not take, or may not have, is written the next time, whatever it was.
    #[test]
    fn what_may_not_be_on_the_disk_is_written_again() {
        let (_root, layout, hardening) = root("decision-journal-fails");
        let journal = ApprovalDecisionJournalStore::new(&layout, hardening);
        journal.look();
        let before = UnconfirmedDecisions::new();
        let made = [(request("req-1"), unconfirmed("dec-1", None, PolicyWriteDelta::default()))].into();
        let folder = layout.path(LayoutKey::Fence).to_path_buf();
        journal.record(&made).unwrap();
        // What another program did to it is nobody's to know.
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::write(&folder, b"in the way").unwrap();
        assert!(journal.record(&before).is_err());
        std::fs::remove_file(&folder).unwrap();
        journal.record(&made).unwrap();
        assert!(folder.join(DECISIONS_FILE).is_file());
    }

    /// Nobody knows then what is owed: it is looked at again while that may help, nothing is written over it, and what is
    /// decided meanwhile is on the disk all the same.
    #[test]
    fn what_cannot_be_read_stays_and_is_read_as_soon_as_it_can_be() {
        let (_root, layout, hardening) = root("decision-journal-unreadable");
        let path = layout.path(LayoutKey::Fence).join(DECISIONS_FILE);
        let run = || ApprovalDecisionJournalStore::new(&layout, hardening.clone());
        let made = |id: &str| (request(&format!("req-{id}")), unconfirmed(id, Some(ApprovalScope::User), everything()));
        let of = |ids: &[&str]| ids.iter().map(|id| made(id)).collect::<UnconfirmedDecisions>();
        run().look();
        let earlier = run();
        earlier.look();
        earlier.record(&of(&["1"])).unwrap();
        let bytes = std::fs::read(&path).unwrap();

        // Something else stands in its place for now.
        let aside = path.with_extension("aside");
        std::fs::rename(&path, &aside).unwrap();
        std::fs::create_dir(&path).unwrap();
        let this = run();
        assert_eq!(this.look(), DecisionsOnDisk { is_closed: true, ..DecisionsOnDisk::default() });
        this.record(&of(&["2"])).unwrap();
        assert!(this.look().is_closed && path.is_dir());
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&aside, &path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "it is as it was");
        assert_eq!(run().look().read, of(&["1", "2"]), "another run finds both");
        assert_eq!(this.look(), DecisionsOnDisk { read: of(&["1"]), is_closed: false });
        this.record(&of(&["1", "2"])).unwrap();
        assert_eq!(run().look().read, of(&["1", "2"]));
        this.record(&of(&["2"])).unwrap();
        assert_eq!(run().look().read, of(&["2"]), "what is settled does not come back");

        // What is no journal of this build is none later either. It stays as it is.
        this.record(&of(&[])).unwrap();
        let path = crate::kept::files_of(&path).unwrap()[0].path(&path);
        for bytes in [&b"{not json"[..], br#"{"v":1,"decisions":{}}"#, br#"{"v":2,"decisions":{},"more":1}"#] {
            std::fs::write(&path, bytes).unwrap();
            let this = run();
            assert_eq!(this.look(), DecisionsOnDisk::default());
            this.record(&of(&["3"])).unwrap();
            assert_eq!((std::fs::read(&path).unwrap(), run().look().read), (bytes.to_vec(), of(&["3"])));
            this.record(&of(&[])).unwrap();
            assert_eq!(run().look().read, of(&[]));
        }
    }
}
