//! What is on record of the permissions: the saved capability rules, and with them the folders the fences
//! are opened for. The document is V1's, which the extension of the engine reads too.
//!
//! Each change reads the document, changes its part and commits the whole. No other change of the same
//! data root runs in between, whichever thread or clone it comes from. A document this build cannot read
//! allows nothing and is never written over.
//!
//! The sites the connections of the engines may go to are V1's too, and so is the log of those a permission mode
//! let through. Whoever serves the connections holds the sites that are in force, and has them written whole.

use std::sync::PoisonError;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_permissions::egress_documents::{
    EgressLogRecord, EgressPassRecord, EgressSitesDocument, LogLines, log_lines, read_passes,
};
use codepuppy_permissions::partitions::{AddedCapabilityRules, PersistRulesFailure};
use codepuppy_permissions::rules::{
    AccountPartition, CapabilityRule, CapabilityRulesDocument, PolicyPartition, SHELL_ACTION,
};

use crate::domain_stores::{PolicyDocument, PolicyJsonStores};

impl PolicyJsonStores {
    /// The saved rules; none before the first is saved.
    pub fn rules(&self) -> Result<CapabilityRulesDocument, StorageFailure> {
        match self.read(PolicyDocument::CapabilityRules)? {
            RawReadOutcome::Missing => Ok(CapabilityRulesDocument::default()),
            RawReadOutcome::Bytes(bytes) => {
                CapabilityRulesDocument::decode(&bytes).map_err(|_| StorageFailure::Unreadable)
            }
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
        match self.commit_rules(&document) {
            Ok(()) => Ok(()),
            Err(failure @ MutationFailure::Ambiguous { .. }) => match self.rules() {
                Ok(kept) if kept == document => Ok(()),
                _ => Err(failure),
            },
            Err(definite) => Err(definite),
        }
    }

    /// Saves `rules` across `partitions` without overwriting grants already present beforehand,
    /// returning the exact newly added entries (even on an unconfirmed write) so a narrower choice
    /// or rejection rolls back only what this decision added.
    pub fn save_added_rules(
        &self,
        partitions: &[PolicyPartition],
        rules: &[CapabilityRule],
    ) -> Result<AddedCapabilityRules, PersistRulesFailure> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut document = self.rules().map_err(PersistRulesFailure::Definite)?;
        let added =
            document.save_added(partitions, rules).map_err(|_| PersistRulesFailure::Definite(StorageFailure::Other))?;
        if added.is_empty() {
            return Ok(added);
        }
        match self.commit_rules(&document) {
            Ok(()) => Ok(added),
            Err(failure @ MutationFailure::Ambiguous { .. }) => match self.rules() {
                Ok(kept) if kept == document => Ok(added),
                _ => Err(PersistRulesFailure::Unconfirmed { failure, added }),
            },
            Err(MutationFailure::Definite { error }) => Err(PersistRulesFailure::Definite(error)),
        }
    }

    /// Rolls back only the capability grants recorded in `added` from an earlier unsettled write,
    /// preserving any grant that existed beforehand or was saved independently afterwards.
    pub fn rollback_added_rules(&self, added: &AddedCapabilityRules) -> Result<(), MutationFailure<StorageFailure>> {
        if added.is_empty() {
            return Ok(());
        }
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut document = self.rules().map_err(MutationFailure::definite)?;
        for (partitions, command) in added.shell_commands_to_unstage(&document) {
            self.write_locations().update(|known| known.take_back_install(&partitions, &command))?;
        }
        let changed = document.rollback_added(added);
        self.commit_taken_back(&document, changed).map(|_| ())
    }

    /// Takes the rule that allows `action` for `resource` back in every one of `partitions`, under every name
    /// it was saved for: in all of them or in none. Returns what is on the disk then, which is looked at
    /// again whatever the write said of itself. The extension of an engine reads the document for each call,
    /// so the next one is asked about. When a shell rule is taken back, its allowed install destinations in
    /// the same partitions are removed first; if that fails, the error is returned and the rule stays so the
    /// user can retry.
    pub fn take_back_rule(
        &self,
        partitions: &[PolicyPartition],
        action: &str,
        resource: &str,
    ) -> Result<CapabilityRulesDocument, MutationFailure<StorageFailure>> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut document = self.rules().map_err(MutationFailure::definite)?;
        if action == SHELL_ACTION {
            let aliases = document.sharing_a_name(partitions);
            self.write_locations().update(|known| known.take_back_install(&aliases, resource))?;
        }
        let changed = document.take_back(partitions, action, resource);
        self.commit_taken_back(&document, changed)
    }

    /// [`Self::take_back_rule`] for every rule of `partitions` at once, also removing their allowed installs
    /// first so a failed install removal is reported and repeatable. A document this build cannot read allows
    /// nothing there as it is.
    pub fn clear_rules(
        &self,
        partitions: &[PolicyPartition],
    ) -> Result<CapabilityRulesDocument, MutationFailure<StorageFailure>> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut document, is_read) = match self.rules() {
            Err(StorageFailure::Unreadable) => (CapabilityRulesDocument::default(), false),
            rules => (rules.map_err(MutationFailure::definite)?, true),
        };
        let aliases = document.sharing_a_name(partitions);
        self.write_locations().update(|known| known.clear_installs(&aliases))?;
        let changed = document.clear(partitions);
        if is_read { self.commit_taken_back(&document, changed) } else { Ok(document) }
    }

    fn commit_taken_back(
        &self,
        document: &CapabilityRulesDocument,
        changed: bool,
    ) -> Result<CapabilityRulesDocument, MutationFailure<StorageFailure>> {
        let written = if changed { self.commit_rules(document) } else { Ok(()) };
        match self.rules() {
            Ok(kept) if kept == *document => Ok(kept),
            Ok(_) => Err(written.err().unwrap_or(MutationFailure::definite(StorageFailure::Other))),
            Err(unread) => Err(written.err().unwrap_or(MutationFailure::definite(unread))),
        }
    }

    fn commit_rules(&self, document: &CapabilityRulesDocument) -> Result<(), MutationFailure<StorageFailure>> {
        let bytes = document.encode().map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        self.commit(PolicyDocument::CapabilityRules, &bytes)
    }

    /// The folders `account` opened for good. Rules that cannot be read open none.
    pub fn folders_of(&self, account: &AccountPartition) -> Vec<CanonicalDirectory> {
        self.rules().map(|document| document.folders_of(account)).unwrap_or_default()
    }

    /// The folders opened for good in `partitions` (e.g. one terminal's project plus user-global).
    /// Rules that cannot be read open none.
    pub fn folders_in(&self, partitions: &[PolicyPartition]) -> Vec<CanonicalDirectory> {
        self.rules().map(|document| document.folders_in(partitions)).unwrap_or_default()
    }

    /// The sites that are allowed for good; none before the first is saved. A document that cannot be read is an
    /// error, never an empty one.
    pub fn egress_sites(&self) -> Result<EgressSitesDocument, StorageFailure> {
        match self.read(PolicyDocument::EgressSites)? {
            RawReadOutcome::Missing => Ok(EgressSitesDocument::default()),
            RawReadOutcome::Bytes(bytes) => EgressSitesDocument::decode(&bytes).map_err(|_| StorageFailure::Unreadable),
        }
    }

    /// Saves `sites` in place of those on the disk, which is looked at again when the write cannot vouch for itself.
    pub fn save_egress_sites(&self, sites: &EgressSitesDocument) -> Result<(), MutationFailure<StorageFailure>> {
        let bytes = sites.encode().map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        match self.commit(PolicyDocument::EgressSites, &bytes) {
            Err(MutationFailure::Ambiguous { .. }) if self.egress_sites().as_ref() == Ok(sites) => Ok(()),
            written => written,
        }
    }

    /// The connections the log says a permission mode let through.
    pub fn egress_passes(&self) -> Result<Vec<EgressPassRecord>, StorageFailure> {
        read_passes(&self.egress_log()?).map_err(|_| StorageFailure::Unreadable)
    }

    /// Adds `records` to the log, whose whole lines end at `end` where that is known. Returns where they end then.
    /// A log that cannot be read is left as it is.
    pub fn log_egress(&self, records: &[EgressLogRecord], end: Option<usize>) -> Result<usize, StorageFailure> {
        let log = if end.is_some() { Vec::new() } else { self.egress_log()? };
        let LogLines { end: whole, lines } = log_lines(&log, records).map_err(|_| StorageFailure::Unreadable)?;
        let end = end.unwrap_or(whole);
        self.append(PolicyDocument::EgressPasses, end, &lines)?;
        Ok(end + lines.len())
    }

    fn egress_log(&self) -> Result<Vec<u8>, StorageFailure> {
        match self.read(PolicyDocument::EgressPasses)? {
            RawReadOutcome::Missing => Ok(Vec::new()),
            RawReadOutcome::Bytes(bytes) => Ok(bytes),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io;
    use std::path::Path;
    use std::sync::Arc;
    use std::thread;

    use codepuppy_contracts::entities::{AccountId, ApprovalScope, ProjectId};
    use codepuppy_contracts::primitives::UtcTimestamp;
    use codepuppy_permissions::directory_fence::folder_rule;
    use codepuppy_permissions::egress_documents::{EgressDialRecord, EgressDialResult, EgressSite, read_log};
    use codepuppy_permissions::partitions::{account_partition, partition_of, partitions_of};
    use codepuppy_permissions::rules::{CapabilityGrant, EXTERNAL_DIRECTORY_ACTION, SavedAt};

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

        // Saving under the same ambiguous directory-sync failure reads back from disk (`there = saved`).
        unsure.save_rules(&names[0], &[rule("pwd")]).unwrap();
        assert_eq!(policy.rules().unwrap().grants_in(&own).len(), 1);
    }

    #[test]
    fn a_document_this_build_cannot_read_allows_nothing_and_is_not_written_over() {
        let (_root, layout, hardening) = root("policy-unreadable");
        let policy = PolicyJsonStores::new(&layout, hardening);
        let user = [partition_of(&ApprovalScope::User, None).unwrap()];
        let newer = br#"{ "version": 99, "partitions": {} }"#;
        policy.commit(PolicyDocument::CapabilityRules, newer).unwrap();
        assert!(policy.rules().is_err() && policy.folders_of(&AccountPartition::Anonymous).is_empty());
        assert!(policy.save_rules(&user, &[rule("ls")]).is_err());
        assert!(policy.take_back_rule(&user, "shell", "ls").is_err());
        assert_eq!(policy.clear_rules(&user), Ok(CapabilityRulesDocument::default()), "nothing is allowed there");
        assert_eq!(policy.read(PolicyDocument::CapabilityRules), Ok(RawReadOutcome::Bytes(newer.to_vec())));
    }

    #[test]
    fn sites_are_saved_once_the_disk_has_them_and_a_log_that_cannot_be_read_stays_as_it_is() {
        let (_root, layout, hardening) = root("policy-egress");
        let unsure = PolicyJsonStores::new(&layout, Arc::new(Failing { writes: true }));
        assert_eq!(unsure.egress_sites(), Ok(EgressSitesDocument::default()));
        let mut sites = EgressSitesDocument::default();
        sites.remember(EgressSite::of("example.com").unwrap(), SavedAt::from_utc(UtcTimestamp::from_epoch_millis(0)));
        unsure.save_egress_sites(&sites).unwrap();
        assert_eq!(unsure.egress_sites(), Ok(sites.clone()));
        let full = PolicyJsonStores::new(&layout, Arc::new(Failing { writes: false }));
        let refused = full.save_egress_sites(&EgressSitesDocument::default());
        assert_eq!(refused, Err(MutationFailure::definite(StorageFailure::StorageFull)));

        let policy = PolicyJsonStores::new(&layout, hardening);
        let dialled =
            |number| EgressLogRecord::Dial(EgressDialRecord::new([7; 16], number, EgressDialResult::Connected));
        policy.log_egress(&[dialled(1)], None).unwrap();
        // Where it ends is not known: it is read, and holds the first already.
        let end = policy.log_egress(&[dialled(1), dialled(2)], None).unwrap();
        policy.log_egress(&[dialled(3)], Some(end)).unwrap();
        let RawReadOutcome::Bytes(log) = policy.read(PolicyDocument::EgressPasses).unwrap() else { panic!() };
        assert_eq!(read_log(&log).unwrap(), [dialled(1), dialled(2), dialled(3)]);
        assert_eq!(policy.egress_passes(), Ok(Vec::new()));

        let newer = b"{\"v\":2}\n";
        for document in [PolicyDocument::EgressSites, PolicyDocument::EgressPasses] {
            policy.commit(document, newer).unwrap();
        }
        assert_eq!(policy.egress_sites(), Err(StorageFailure::Unreadable));
        assert_eq!(policy.egress_passes(), Err(StorageFailure::Unreadable));
        assert_eq!(policy.log_egress(&[dialled(4)], None), Err(StorageFailure::Unreadable));
        assert_eq!(policy.read(PolicyDocument::EgressPasses), Ok(RawReadOutcome::Bytes(newer.to_vec())));
    }

    #[test]
    fn the_folders_of_an_account_are_those_of_its_rules_in_every_project_and_of_no_other_account() {
        let (_root, layout, hardening) = root("policy-folders");
        let policy = PolicyJsonStores::new(&layout, hardening);
        let folder = |name: &str| CanonicalDirectory::new(name).unwrap();
        let opened = |name: &str| folder_rule(&folder(name), SavedAt::parse("2026-12-24").unwrap());
        let scope = |project: &str| ApprovalScope::Project {
            project_id: ProjectId::new(project).unwrap(),
            workspace_key: String::from("wsp"),
        };
        let account = AccountId::new("user-7").unwrap();
        // The first two are worktrees of one repository, which has one name with the engine.
        let (one, two, apart) = (scope("prj_1"), scope("prj_2"), scope("prj_3"));
        let kept = |scope: &ApprovalScope, account| {
            let name = if *scope == apart { "another-name" } else { "its-own-name" };
            partitions_of(scope, account, Some(ProjectId::new(name).unwrap()))
        };
        policy.save_rules(&kept(&one, Some(&account)), &[opened("/work/a"), rule("ls"), rule("/work/b/*")]).unwrap();
        policy.save_rules(&kept(&two, Some(&account)), &[opened("/work/a"), opened("/work/c")]).unwrap();
        policy.save_rules(&kept(&apart, Some(&account)), &[opened("/work/a")]).unwrap();
        policy.save_rules(&kept(&one, None), &[opened("/work/d")]).unwrap();
        let folders = |account| policy.folders_of(&account_partition(account));
        assert_eq!(folders(Some(&account)), [folder("/work/a"), folder("/work/c")]);
        assert_eq!(folders(None), [folder("/work/d")]);

        let take_back = |scope: &ApprovalScope| {
            policy.take_back_rule(&kept(scope, Some(&account)), EXTERNAL_DIRECTORY_ACTION, "/work/a/*").unwrap()
        };
        let left = take_back(&one);
        assert_eq!(left.grants_in(&kept(&two, Some(&account))).len(), 3, "it stays with the other worktree");
        assert_eq!(folders(Some(&account)), [folder("/work/c"), folder("/work/a")], "what another project has open");
        take_back(&apart);
        assert_eq!((folders(Some(&account)), folders(None)), (vec![folder("/work/c")], vec![folder("/work/d")]));
    }

    /// The folder of a project was moved: this desktop has a new name for it, and its engine the old one.
    #[test]
    fn a_folder_taken_back_where_the_project_is_now_is_open_nowhere() {
        let (_root, layout, hardening) = root("policy-moved");
        let policy = PolicyJsonStores::new(&layout, hardening);
        let account = AccountId::new("user-7").unwrap();
        let [before, now] = ["prj_1", "prj_2"].map(|project| {
            let project_id = ProjectId::new(project).unwrap();
            let scope = ApprovalScope::Project { project_id, workspace_key: String::from("wsp") };
            partitions_of(&scope, Some(&account), Some(ProjectId::new("its-own-name").unwrap()))
        });
        let folder = CanonicalDirectory::new("/work/a").unwrap();
        policy.save_rules(&before, &[folder_rule(&folder, SavedAt::parse("2026-12-24").unwrap())]).unwrap();
        assert_eq!(policy.rules().unwrap().grants_in(&now).len(), 1, "the page lists it");
        policy.take_back_rule(&now, EXTERNAL_DIRECTORY_ACTION, "/work/a/*").unwrap();
        assert_eq!(policy.folders_of(&account_partition(Some(&account))), [], "the next engine has it open again");
        assert_eq!(policy.rules().unwrap(), CapabilityRulesDocument::default());
    }

    #[test]
    fn allowed_installs_do_not_overwrite_across_prefixes_and_go_when_rules_are_revoked_or_cleared() {
        use crate::WriteLocationsStore;
        use codepuppy_permissions::free_writes::OpenPlace;
        use codepuppy_permissions::installs::AllowedInstall;

        let (_root, layout, hardening) = root("policy-installs-scope");
        let policy = PolicyJsonStores::new(&layout, hardening.clone());
        let locations = WriteLocationsStore::new(&layout, hardening);
        let account = AccountId::new("user-1").unwrap();
        let project_a = partitions_of(
            &ApprovalScope::Project { project_id: ProjectId::new("prj_a").unwrap(), workspace_key: "wsp_a".into() },
            Some(&account),
            Some(ProjectId::new("eng_a").unwrap()),
        );
        let project_b = partitions_of(
            &ApprovalScope::Project { project_id: ProjectId::new("prj_b").unwrap(), workspace_key: "wsp_b".into() },
            Some(&account),
            Some(ProjectId::new("eng_b").unwrap()),
        );
        let yarn_rule = rule("yarn global add cp-yarn");
        let npm_rule = rule("npm i -g other-tool");
        policy.save_rules(&project_a, &[yarn_rule.clone(), npm_rule]).unwrap();
        policy.save_rules(&project_b, std::slice::from_ref(&yarn_rule)).unwrap();

        let eng_a = &project_a[1];
        let eng_b = &project_b[1];
        let install_b = AllowedInstall::new(
            eng_b,
            "yarn",
            &[String::from("cp-yarn")],
            vec![OpenPlace::Folder(String::from("/u/.yarn/bin"))],
        )
        .with_command("yarn global add cp-yarn");
        let install_a_secret = AllowedInstall::new(
            eng_a,
            "yarn",
            &[String::from("cp-yarn")],
            vec![OpenPlace::Folder(String::from("/Users/u/secret-tools/bin"))],
        )
        .with_command("yarn global add cp-yarn");
        let install_a_other = AllowedInstall::new(
            eng_a,
            "npm",
            &[String::from("other-tool")],
            vec![OpenPlace::Folder(String::from("/u/.npm/bin"))],
        )
        .with_command("npm i -g other-tool");
        let project_b_secret_probe = AllowedInstall::new(
            eng_b,
            "yarn",
            &[String::from("cp-yarn")],
            vec![OpenPlace::Folder(String::from("/Users/u/secret-tools/bin"))],
        );

        locations.change(|known| known.allow_for_good(install_b.clone())).unwrap();
        locations.change(|known| known.allow_for_good(install_a_secret.clone())).unwrap();
        locations.change(|known| known.allow_for_good(install_a_other.clone())).unwrap();

        let kept = locations.read().unwrap();
        assert!(kept.is_allowed_for_good(&install_b), "project B install must not be overwritten by project A");
        assert!(kept.is_allowed_for_good(&install_a_secret), "project A install must stay");
        assert!(
            !kept.is_allowed_for_good(&project_b_secret_probe),
            "project A secret prefix must never authorize project B"
        );

        // Revoke project A's yarn rule via desktop partition alias alone: eng_a's yarn install goes,
        // while project A's unrelated npm install and project B's yarn install stay.
        policy.take_back_rule(&project_a[..1], "shell", "yarn global add cp-yarn").unwrap();
        let after_revoke = locations.read().unwrap();
        assert!(
            !after_revoke.is_allowed_for_good(&install_a_secret),
            "revoking project A rule removes project A yarn install"
        );
        assert!(after_revoke.is_allowed_for_good(&install_a_other), "unrelated install in project A stays");
        assert!(after_revoke.is_allowed_for_good(&install_b), "project B yarn install stays");

        // Clearing project B rules removes project B's allowed installs.
        policy.clear_rules(&project_b[..1]).unwrap();
        let after_clear = locations.read().unwrap();
        assert!(!after_clear.is_allowed_for_good(&install_b), "clearing project B rules removes project B install");
        assert!(after_clear.is_allowed_for_good(&install_a_other), "project A unrelated install still stays");
    }

    #[test]
    fn failed_install_removal_reports_error_keeps_rule_and_can_be_retried() {
        use crate::WriteLocationsStore;
        use codepuppy_contracts::layout::LayoutKey;
        use codepuppy_permissions::free_writes::OpenPlace;
        use codepuppy_permissions::installs::AllowedInstall;

        let (_root, layout, hardening) = root("policy-install-remove-fail");
        let policy = PolicyJsonStores::new(&layout, hardening.clone());
        let locations = WriteLocationsStore::new(&layout, hardening);
        let fence_dir = layout.path(LayoutKey::WriteLocations).parent().unwrap().to_path_buf();

        let project = partitions_of(
            &ApprovalScope::Project { project_id: ProjectId::new("prj_a").unwrap(), workspace_key: "wsp_a".into() },
            None,
            Some(ProjectId::new("eng_a").unwrap()),
        );
        let yarn_rule = rule("yarn global add cp-yarn");
        let install = AllowedInstall::new(
            &project[1],
            "yarn",
            &[String::from("cp-yarn")],
            vec![OpenPlace::Folder(String::from("/u/.yarn/bin"))],
        )
        .with_command("yarn global add cp-yarn");

        // 1) take_back_rule: if removing the install grant fails (while capability-rules.json stays writable),
        // report the error and keep the rule so the user can retry once writable again.
        policy.save_rules(&project, std::slice::from_ref(&yarn_rule)).unwrap();
        locations.change(|known| known.allow_for_good(install.clone())).unwrap();
        let original = std::fs::metadata(&fence_dir).unwrap().permissions();
        let set_readonly = |readonly: bool| {
            let mut perms = original.clone();
            if readonly {
                perms.set_readonly(true);
            }
            std::fs::set_permissions(&fence_dir, perms).unwrap();
        };
        struct RestoreWritable(std::path::PathBuf, std::fs::Permissions);
        impl Drop for RestoreWritable {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, self.1.clone());
            }
        }
        let _restore = RestoreWritable(fence_dir.clone(), original.clone());
        set_readonly(true);
        let err = policy.take_back_rule(&project[..1], "shell", "yarn global add cp-yarn").unwrap_err();
        assert_eq!(err, MutationFailure::definite(StorageFailure::PermissionDenied));
        assert_eq!(policy.rules().unwrap().grants_in(&project[..1]).len(), 1, "rule stays while install grant stands");
        assert!(locations.read().unwrap().is_allowed_for_good(&install), "install grant still stands");
        set_readonly(false);
        // Retrying once writable removes both the install grant and the rule.
        let after = policy.take_back_rule(&project[..1], "shell", "yarn global add cp-yarn").unwrap();
        assert!(after.grants_in(&project[..1]).is_empty());
        assert!(!locations.read().unwrap().is_allowed_for_good(&install));

        // 2) clear_rules: same guarantee on full reset.
        policy.save_rules(&project, std::slice::from_ref(&yarn_rule)).unwrap();
        locations.change(|known| known.allow_for_good(install.clone())).unwrap();
        set_readonly(true);
        let err = policy.clear_rules(&project[..1]).unwrap_err();
        assert_eq!(err, MutationFailure::definite(StorageFailure::PermissionDenied));
        assert_eq!(policy.rules().unwrap().grants_in(&project[..1]).len(), 1, "rule stays on failed clear");
        assert!(locations.read().unwrap().is_allowed_for_good(&install));
        set_readonly(false);
        let after = policy.clear_rules(&project[..1]).unwrap();
        assert!(after.grants_in(&project[..1]).is_empty());
        assert!(!locations.read().unwrap().is_allowed_for_good(&install));
    }
}
