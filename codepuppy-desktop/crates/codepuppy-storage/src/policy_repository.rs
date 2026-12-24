//! What is on record of the permissions: the saved capability rules, and the folders the fence lets the
//! engine write. Both documents are V1's, which the extension of the engine and its fence planner read.
//!
//! Each change reads the document, changes its part and commits the whole. No other change of the same
//! data root runs in between, whichever thread or clone it comes from. A document this build cannot read
//! allows nothing and is never written over.

use std::sync::PoisonError;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_permissions::rules::{CapabilityRule, CapabilityRulesDocument, PolicyPartition};
use serde::{Deserialize, Serialize};

use crate::domain_stores::{PolicyDocument, PolicyJsonStores};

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

impl PolicyJsonStores {
    /// The saved rules; none before the first is saved.
    pub fn rules(&self) -> Result<CapabilityRulesDocument, StorageFailure> {
        match self.read(PolicyDocument::CapabilityRules)? {
            RawReadOutcome::Missing => Ok(CapabilityRulesDocument::default()),
            RawReadOutcome::Bytes(bytes) => CapabilityRulesDocument::decode(&bytes).map_err(|_| StorageFailure::Other),
        }
    }

    /// Saves `rules` in each of `partitions` at once, with the names those are, in the bytes V1 writes. A rule
    /// the document cannot state is refused before anything is written.
    pub fn save_rules(
        &self,
        partitions: &[PolicyPartition],
        rules: &[CapabilityRule],
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut document = self.rules().map_err(MutationFailure::definite)?;
        document.save(partitions, rules).map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.commit_rules(&document)
    }

    /// Takes the rule that allows `action` for `resource` back in every one of `partitions`, under every name
    /// it was saved for: in all of them or in none. Returns what is on the disk then, which is looked at
    /// again whatever the write said of itself. The extension of an engine reads the document for each call,
    /// so the next one is asked about.
    pub fn take_back_rule(
        &self,
        partitions: &[PolicyPartition],
        action: &str,
        resource: &str,
    ) -> Result<CapabilityRulesDocument, MutationFailure<StorageFailure>> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut document = self.rules().map_err(MutationFailure::definite)?;
        let written =
            if document.take_back(partitions, action, resource) { self.commit_rules(&document) } else { Ok(()) };
        match self.rules() {
            Ok(kept) if kept == document => Ok(kept),
            Ok(_) => Err(written.err().unwrap_or(MutationFailure::definite(StorageFailure::Other))),
            Err(unread) => Err(written.err().unwrap_or(MutationFailure::definite(unread))),
        }
    }

    fn commit_rules(&self, document: &CapabilityRulesDocument) -> Result<(), MutationFailure<StorageFailure>> {
        let bytes = document.encode().map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.commit(PolicyDocument::CapabilityRules, &bytes)
    }

    /// The fence truth; `None` for one this build cannot read.
    fn write_locations(&self) -> Option<WritableLocations> {
        match self.read(PolicyDocument::WriteLocations).ok()? {
            RawReadOutcome::Missing => Some(WritableLocations { v: WRITE_LOCATIONS_VERSION, entries: Vec::new() }),
            RawReadOutcome::Bytes(bytes) => {
                let truth = serde_json::from_slice::<WritableLocations>(&bytes).ok();
                truth.filter(|truth| truth.v == WRITE_LOCATIONS_VERSION)
            }
        }
    }

    /// The directories the fence truth lets the engine write. A truth that cannot be read grants nothing.
    pub fn granted_write_locations(&self) -> Vec<String> {
        let entries = self.write_locations().map(|truth| truth.entries).unwrap_or_default();
        let directories = entries.into_iter().filter(|entry| entry.kind == LocationKind::Directory);
        directories.map(|entry| entry.target_path).collect()
    }

    /// Adds `directories` to the fence's writable locations in one write, which only the desktop writes and
    /// the engine's fence planner reads at its next revision.
    pub fn grant_write_locations(
        &self,
        directories: &[CanonicalDirectory],
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let refused = || MutationFailure::definite(StorageFailure::Other);
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut truth = self.write_locations().ok_or_else(refused)?;
        let known = truth.entries.len();
        for path in directories.iter().map(CanonicalDirectory::as_str) {
            if !truth.entries.iter().any(|entry| entry.source_path == path && entry.kind == LocationKind::Directory) {
                truth.entries.push(WritableLocation {
                    source_path: path.to_owned(),
                    target_path: path.to_owned(),
                    kind: LocationKind::Directory,
                });
            }
        }
        if truth.entries.len() == known {
            return Ok(());
        }
        let mut bytes = serde_json::to_vec_pretty(&truth).map_err(|_| refused())?;
        bytes.push(b'\n');
        self.commit(PolicyDocument::WriteLocations, &bytes)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io;
    use std::path::Path;
    use std::sync::Arc;
    use std::thread;

    use codepuppy_contracts::entities::{ApprovalScope, ProjectId};
    use codepuppy_permissions::partitions::{partition_of, partitions_of};
    use codepuppy_permissions::rules::{CapabilityGrant, SavedAt};

    use super::*;
    use crate::io::WriteHardening;
    use crate::test_support::root;

    fn rule(resource: &str) -> CapabilityRule {
        CapabilityRule::from(CapabilityGrant {
            action: String::from("shell"),
            resource: resource.to_owned(),
            exact: true,
            saved_at: SavedAt::parse("2026-12-24").unwrap(),
        })
    }

    #[test]
    fn what_is_saved_and_taken_back_at_the_same_moment_is_all_kept() {
        let (_root, layout, hardening) = root("policy-rules");
        let policy = PolicyJsonStores::new(&layout, hardening);
        let user = [partition_of(&ApprovalScope::User, None).unwrap()];
        let old: Vec<_> = (0..20).map(|number| rule(&format!("old {number}"))).collect();
        policy.save_rules(&user, &old).unwrap();
        thread::scope(|scope| {
            for writer in 0..2 {
                let (policy, user) = (policy.clone(), &user);
                scope.spawn(move || {
                    for number in 0..20 {
                        policy.save_rules(user, &[rule(&format!("new {writer} {number}"))]).unwrap();
                    }
                });
            }
            let (policy, user) = (policy.clone(), &user);
            scope.spawn(move || {
                for number in 0..20 {
                    policy.take_back_rule(user, "shell", &format!("old {number}")).unwrap();
                }
            });
        });
        let document = policy.rules().unwrap();
        let kept = document.grants_in(&user);
        assert_eq!(kept.len(), 40);
        assert!(kept.iter().all(|grant| grant.resource.starts_with("new ")), "what was taken back stays gone");
    }

    /// Cannot write a file, or cannot say whether what was written stays.
    struct Failing {
        writes: bool,
    }

    impl WriteHardening for Failing {
        fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
            if self.writes { Ok(()) } else { Err(io::ErrorKind::StorageFull.into()) }
        }

        fn sync_directory(&self, _: &Path) -> io::Result<()> {
            Err(io::ErrorKind::Other.into())
        }
    }

    #[test]
    fn a_rule_is_taken_back_under_every_name_or_under_none_and_the_disk_says_which() {
        let (_root, layout, hardening) = root("policy-names");
        let project = ProjectId::new("prj_1").unwrap();
        let scope = ApprovalScope::Project { project_id: project, workspace_key: String::from("wsp_1") };
        let named = |name: &str| partitions_of(&scope, None, Some(ProjectId::new(name).unwrap()));
        let names = [named("engine-1"), named("engine-2")];
        let policy = PolicyJsonStores::new(&layout, hardening);
        for names in &names {
            policy.save_rules(names, &[rule("ls")]).unwrap();
        }
        let own = partitions_of(&scope, None, None);
        let is_kept = |partition: &PolicyPartition| !policy.rules().unwrap().grants_for(partition).is_empty();

        let full = PolicyJsonStores::new(&layout, Arc::new(Failing { writes: false }));
        let refused = full.take_back_rule(&own, "shell", "ls").unwrap_err();
        assert_eq!(refused, MutationFailure::definite(StorageFailure::StorageFull));
        assert!(names.iter().flatten().all(is_kept));

        // The write cannot vouch for itself, and it did take the rule back.
        let unsure = PolicyJsonStores::new(&layout, Arc::new(Failing { writes: true }));
        let left = unsure.take_back_rule(&own, "shell", "ls").unwrap();
        assert_eq!((left, names.iter().flatten().any(is_kept)), (CapabilityRulesDocument::default(), false));
    }

    #[test]
    fn a_document_this_build_cannot_read_allows_nothing_and_is_not_written_over() {
        let (_root, layout, hardening) = root("policy-unreadable");
        let policy = PolicyJsonStores::new(&layout, hardening);
        let user = [partition_of(&ApprovalScope::User, None).unwrap()];
        let folder = CanonicalDirectory::new("/work").unwrap();
        let newer = br#"{ "v": 99, "version": 99 }"#;
        for document in [PolicyDocument::CapabilityRules, PolicyDocument::WriteLocations] {
            policy.commit(document, newer).unwrap();
        }
        assert!(policy.rules().is_err() && policy.granted_write_locations().is_empty());
        assert!(policy.save_rules(&user, &[rule("ls")]).is_err());
        assert!(policy.take_back_rule(&user, "shell", "ls").is_err());
        assert!(policy.grant_write_locations(&[folder]).is_err());
        for document in [PolicyDocument::CapabilityRules, PolicyDocument::WriteLocations] {
            assert_eq!(policy.read(document), Ok(RawReadOutcome::Bytes(newer.to_vec())));
        }
    }

    #[test]
    fn a_folder_is_on_record_once_and_two_grants_at_the_same_moment_are_both_kept() {
        let (_root, layout, hardening) = root("policy-folders");
        let policy = PolicyJsonStores::new(&layout, hardening);
        let folder = |name: String| CanonicalDirectory::new(name).unwrap();
        thread::scope(|scope| {
            for writer in 0..2 {
                let policy = policy.clone();
                scope.spawn(move || {
                    for number in 0..20 {
                        policy.grant_write_locations(&[folder(format!("/work/{writer}/{number}"))]).unwrap();
                    }
                });
            }
        });
        assert_eq!(policy.granted_write_locations().len(), 40);
        let before = policy.read(PolicyDocument::WriteLocations);
        policy.grant_write_locations(&[folder(String::from("/work/1/1"))]).unwrap();
        assert_eq!(policy.read(PolicyDocument::WriteLocations), before);
    }
}
