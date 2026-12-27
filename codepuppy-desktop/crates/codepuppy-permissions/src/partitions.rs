//! Where what the user allowed for good counts: for whom, and in which project (EP-11).
//!
//! A rule of a project is kept under two names of it. This desktop's is that of the folder it was opened as: under it
//! a rule holds there, whatever the engine calls the project, and this desktop answers a request by no other. The
//! engine's, which the caller says, is another one after the first commit and after a remote was added, and the
//! worktrees and copies of one repository all have it. The extension of the engine reads this document as well and
//! looks a call up under both (`isSaved` of `packages/ext/src/policy/index.ts`): what was allowed while a repository
//! had such a name, it lets through in those too.
//!
//! Nobody can tell the engine's name while the folder is not there. The document therefore keeps every name a
//! rule of the project was saved under, and a rule is taken back under all of them: what is taken back in one of
//! the projects that share a name is taken back in all.

use codepuppy_contracts::entities::{AccountId, ApprovalScope, ProjectId};
use codepuppy_contracts::primitives::{MutationFailure, Sha256Digest};
use codepuppy_contracts::storage::StorageFailure;

use crate::fingerprint::ApprovalFacts;
use crate::press::Needed;
use crate::rules::{
    AccountPartition, CapabilityGrant, CapabilityRule, CapabilityRulesDocument, PolicyPartition, PolicySelector,
    RuleEffect, RulesDocumentError, SHELL_ACTION, SavedAt, WorkspacePartition,
};

/// The action of an entry that says what else a project is called. No engine asks for it.
const NAMED: &str = "project";

/// Before the name of a project, the workspace that keeps what else that is called.
const NAMES_OF: &str = "names-of:";

/// Whose rules those of the signed-in `account` are: the name the host saves them under, and the one an
/// engine is told as it starts and looks them up by. The id itself is personal and stays with the host.
pub fn policy_account(account: &AccountId) -> Option<AccountPartition> {
    let name = format!("acct:{}", Sha256Digest::hash_bytes(account.as_str().as_bytes()).to_hex());
    // A name of this form is always an id. If it were not, nothing is saved as if nobody was signed in.
    AccountId::new(name).ok().map(|account_id| AccountPartition::Account { account_id })
}

/// Whose rules what works for `account` goes by; those of nobody while nobody is signed in.
pub fn account_partition(account: Option<&AccountId>) -> AccountPartition {
    account.and_then(policy_account).unwrap_or(AccountPartition::Anonymous)
}

/// The partition a persistent approval scope is saved in, under `account`.
pub fn partition_of(scope: &ApprovalScope, account: Option<&AccountId>) -> Option<PolicyPartition> {
    let workspace = match scope {
        ApprovalScope::Project { project_id, .. } => WorkspacePartition::Project { project_id: project_id.clone() },
        ApprovalScope::User => WorkspacePartition::UserGlobal,
        ApprovalScope::Once | ApprovalScope::Session => return None,
    };
    let account = match account {
        Some(account) => policy_account(account)?,
        None => AccountPartition::Anonymous,
    };
    Some(PolicyPartition { account, workspace })
}

/// Every partition a persistent approval is kept in under `account`. One of a project is kept under this
/// desktop's name of it and under `engines`, what the engine calls it. `engines` is `None` where the
/// engine has no project of its own, whose rules it keeps with those of every other place: what is allowed
/// in one project is not saved there.
pub fn partitions_of(
    scope: &ApprovalScope,
    account: Option<&AccountId>,
    engines: Option<ProjectId>,
) -> Vec<PolicyPartition> {
    let Some(own) = partition_of(scope, account) else { return Vec::new() };
    let engines = engines.filter(|_| matches!(scope, ApprovalScope::Project { .. }));
    let engines = engines.map(|project_id| PolicyPartition {
        account: own.account.clone(),
        workspace: WorkspacePartition::Project { project_id },
    });
    [own].into_iter().chain(engines).collect()
}

/// One saved capability grant listed for a window's active project and user-global partitions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedGrant {
    pub action: String,
    pub resource: String,
    pub is_everywhere: bool,
    pub saved_at: SavedAt,
}

/// The project and user-global partitions a window lists and takes rules back from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RulePartitions {
    /// Those of its project, under every name of it.
    pub of_project: Vec<PolicyPartition>,
    pub everywhere: Vec<PolicyPartition>,
}

impl RulePartitions {
    pub fn of(&self, is_everywhere: bool) -> &[PolicyPartition] {
        if is_everywhere { &self.everywhere } else { &self.of_project }
    }

    /// What `document` allows here: in the project first, then everywhere.
    pub fn listed(&self, document: &CapabilityRulesDocument) -> Vec<ListedGrant> {
        let of = |partitions, is_everywhere| {
            document.grants_in(partitions).into_iter().map(move |grant| ListedGrant {
                action: grant.action.clone(),
                resource: grant.resource.clone(),
                is_everywhere,
                saved_at: grant.saved_at.clone(),
            })
        };
        of(&self.of_project, false).chain(of(&self.everywhere, true)).collect()
    }
}

/// What one save needs in [`CapabilityRulesDocument`]: the grants it added, and those that were there already.
pub type AddedCapabilityRules = Needed<(PolicyPartition, CapabilityGrant)>;

impl AddedCapabilityRules {
    /// Shell commands in `self` that are still present in `document` as added by this decision,
    /// paired with their shared-name partition sets so allowed install locations can be removed too.
    pub fn shell_commands_to_unstage(&self, document: &CapabilityRulesDocument) -> Vec<(Vec<PolicyPartition>, String)> {
        let mut out: Vec<(Vec<PolicyPartition>, String)> = Vec::new();
        for (partition, grant) in &self.added {
            if grant.action == SHELL_ACTION && document.grants_for(partition).contains(grant) {
                let aliases = document.sharing_a_name(std::slice::from_ref(partition));
                if !out.iter().any(|(known_parts, cmd)| known_parts == &aliases && cmd == &grant.resource) {
                    out.push((aliases, grant.resource.clone()));
                }
            }
        }
        out
    }
}

/// Failure when saving capability rules, carrying any additions that may have landed on disk during
/// an unconfirmed write so a narrower choice or rejection rolls back only those additions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersistRulesFailure {
    Definite(StorageFailure),
    Unconfirmed { failure: MutationFailure<StorageFailure>, added: AddedCapabilityRules },
}

impl PersistRulesFailure {
    pub fn into_mutation_failure(self) -> MutationFailure<StorageFailure> {
        match self {
            Self::Definite(error) => MutationFailure::definite(error),
            Self::Unconfirmed { failure, .. } => failure,
        }
    }
}

/// Where the document keeps what else the project of `own` is called: a workspace beside its own, which no
/// engine looks anything up in.
fn names_of(own: &PolicyPartition) -> Option<PolicyPartition> {
    let WorkspacePartition::Project { project_id } = &own.workspace else { return None };
    let project_id = ProjectId::new(format!("{NAMES_OF}{project_id}")).ok()?;
    Some(PolicyPartition { account: own.account.clone(), workspace: WorkspacePartition::Project { project_id } })
}

impl CapabilityRulesDocument {
    /// Saves `rules` in each of `partitions`, those of one scope as [`partitions_of`] says them, together with
    /// the names they are.
    pub fn save(&mut self, partitions: &[PolicyPartition], rules: &[CapabilityRule]) -> Result<(), RulesDocumentError> {
        for rule in rules {
            for partition in partitions {
                self.upsert(partition, rule.clone())?;
            }
            let (Some((own, others)), PolicySelector::Capability(grant)) = (partitions.split_first(), &rule.selector)
            else {
                continue;
            };
            let Some(names) = names_of(own) else { continue };
            for other in others {
                let named = CapabilityGrant {
                    action: NAMED.to_owned(),
                    resource: other.workspace.key().to_owned(),
                    exact: true,
                    saved_at: grant.saved_at.clone(),
                };
                self.upsert(&names, named.into())?;
            }
        }
        Ok(())
    }

    /// Saves `rules` across `partitions` without overwriting grants whose `(action, resource)` was
    /// already present before this call, returning exactly which were added and which were there.
    pub fn save_added(
        &mut self,
        partitions: &[PolicyPartition],
        rules: &[CapabilityRule],
    ) -> Result<AddedCapabilityRules, RulesDocumentError> {
        let mut next = self.clone();
        let mut needed = AddedCapabilityRules::default();
        let mut keep = |partition: &PolicyPartition, grant: &CapabilityGrant| {
            let there = next.grants_for(partition).iter().find(|there| there.key() == grant.key()).cloned();
            match there {
                // One that could not be saved is refused all the same.
                Some(there) => {
                    CapabilityRulesDocument::default().upsert(partition, grant.clone().into())?;
                    needed.found.push((partition.clone(), there));
                }
                None => {
                    next.upsert(partition, grant.clone().into())?;
                    needed.added.push((partition.clone(), grant.clone()));
                }
            }
            Ok::<_, RulesDocumentError>(())
        };
        for rule in rules {
            let CapabilityRule {
                selector: PolicySelector::Capability(grant),
                effect: RuleEffect::Allow,
                binding_evidence_digest: None,
            } = rule
            else {
                return Err(RulesDocumentError::NotPersistable);
            };
            partitions.iter().try_for_each(|partition| keep(partition, grant))?;
            let Some((own, others)) = partitions.split_first() else { continue };
            let Some(names) = names_of(own) else { continue };
            for other in others {
                let named = CapabilityGrant {
                    action: NAMED.to_owned(),
                    resource: other.workspace.key().to_owned(),
                    exact: true,
                    saved_at: grant.saved_at.clone(),
                };
                keep(&names, &named)?;
            }
        }
        *self = next;
        Ok(needed)
    }

    /// Rolls back only the grants in `added` that still stand as written by that decision, preserving
    /// any grant that existed beforehand or was saved independently afterwards.
    pub fn rollback_added(&mut self, added: &AddedCapabilityRules) -> bool {
        let mut changed = false;
        for (partition, grant) in &added.added {
            if grant.action == NAMED {
                continue;
            }
            if self.grants_for(partition).contains(grant) {
                changed |= self.remove(partition, &PolicySelector::Capability(grant.clone()));
            }
        }
        for (names_partition, named_grant) in &added.added {
            if named_grant.action != NAMED {
                continue;
            }
            let Ok(alias_id) = ProjectId::new(&named_grant.resource) else { continue };
            let alias = PolicyPartition {
                account: names_partition.account.clone(),
                workspace: WorkspacePartition::Project { project_id: alias_id },
            };
            if self.grants_for(&alias).is_empty() && self.grants_for(names_partition).contains(named_grant) {
                changed |= self.remove(names_partition, &PolicySelector::Capability(named_grant.clone()));
            }
        }
        changed
    }

    /// What else the project of `own` was called as rules of it were saved.
    fn named(&self, own: &PolicyPartition) -> Vec<PolicyPartition> {
        let names = names_of(own).map(|names| self.grants_for(&names)).unwrap_or_default().iter();
        let names =
            names.filter(|entry| entry.action == NAMED).filter_map(|entry| ProjectId::new(&entry.resource).ok());
        let workspaces = names.map(|project_id| WorkspacePartition::Project { project_id });
        workspaces.map(|workspace| PolicyPartition { account: own.account.clone(), workspace }).collect()
    }

    /// `partitions` under every name that is known of their projects.
    fn under_every_name(&self, partitions: &[PolicyPartition]) -> Vec<PolicyPartition> {
        let mut every = partitions.to_vec();
        for partition in partitions.iter().flat_map(|partition| self.named(partition)) {
            if !every.contains(&partition) {
                every.push(partition);
            }
        }
        every
    }

    /// The projects of which a rule was saved under the name `name`.
    fn projects_named(&self, name: &PolicyPartition) -> Vec<PolicyPartition> {
        let own = |workspace: &WorkspacePartition| match workspace {
            WorkspacePartition::Project { project_id } => {
                ProjectId::new(project_id.as_str().strip_prefix(NAMES_OF)?).ok()
            }
            _ => None,
        };
        let projects = self.workspaces_of(&name.account).filter_map(own);
        let projects = projects.map(|project_id| PolicyPartition {
            account: name.account.clone(),
            workspace: WorkspacePartition::Project { project_id },
        });
        projects.filter(|project| self.named(project).contains(name)).collect()
    }

    /// `partitions` with every project that shares a name with theirs, under all the names of each.
    pub fn sharing_a_name(&self, partitions: &[PolicyPartition]) -> Vec<PolicyPartition> {
        let mut every = partitions.to_vec();
        let mut looked_at = 0;
        while let Some(partition) = every.get(looked_at).cloned() {
            looked_at += 1;
            for other in self.named(&partition).into_iter().chain(self.projects_named(&partition)) {
                if !every.contains(&other) {
                    every.push(other);
                }
            }
        }
        every
    }

    /// Whether the user allowed the call `facts` state for good in the project kept in `partitions` ([`partitions_of`]).
    /// They said so of its folder: only the first, this desktop's name of that, tells. Others have the engine's too.
    pub fn remembers_in(&self, partitions: &[PolicyPartition], facts: &ApprovalFacts) -> bool {
        partitions.first().is_some_and(|own| self.remembers(own, facts))
    }

    /// Whether what they allowed there, told in the same way, covers all `resources` of capability `action`.
    pub fn remembers_action_in(&self, partitions: &[PolicyPartition], action: &str, resources: &[String]) -> bool {
        partitions.first().is_some_and(|own| self.remembers_action(own, action, resources))
    }

    /// What is allowed in any of `partitions`, whatever else their projects were called, each action and
    /// resource once.
    pub fn grants_in(&self, partitions: &[PolicyPartition]) -> Vec<&CapabilityGrant> {
        let mut grants: Vec<&CapabilityGrant> = Vec::new();
        for grant in self.under_every_name(partitions).iter().flat_map(|partition| self.grants_for(partition)) {
            if !grants.iter().any(|known| (&known.action, &known.resource) == (&grant.action, &grant.resource)) {
                grants.push(grant);
            }
        }
        grants
    }

    /// Takes the grant of `action` for `resource` out of every one of `partitions`, whatever else their
    /// projects were called as it was saved, and out of every project that shares one of those names: left
    /// there it would count for nobody, and its folder would stay open. Returns whether it was in any.
    pub fn take_back(&mut self, partitions: &[PolicyPartition], action: &str, resource: &str) -> bool {
        let every = self.sharing_a_name(partitions);
        let mut removed = false;
        for partition in &every {
            removed |= self.take_out(partition, |grant| (&*grant.action, &*grant.resource) == (action, resource));
        }
        // The names go with the last rule that is saved under any of them.
        for own in &every {
            let named = self.named(own);
            if [own].into_iter().chain(&named).all(|name| self.grants_for(name).is_empty())
                && let Some(names) = names_of(own)
            {
                self.take_out(&names, |entry| entry.action == NAMED);
            }
        }
        removed
    }

    /// [`Self::take_back`] for everything that is allowed in any of `partitions`.
    pub fn clear(&mut self, partitions: &[PolicyPartition]) -> bool {
        let grants: Vec<_> = self.grants_in(partitions).into_iter().cloned().collect();
        let mut removed = false;
        for grant in grants {
            removed |= self.take_back(partitions, &grant.action, &grant.resource);
        }
        removed
    }

    /// Takes every grant `which` is true of out of `partition`. Returns whether there was one.
    fn take_out(&mut self, partition: &PolicyPartition, which: impl Fn(&CapabilityGrant) -> bool) -> bool {
        let gone: Vec<_> = self.grants_for(partition).iter().filter(|grant| which(grant)).cloned().collect();
        let mut removed = false;
        for grant in gone {
            removed |= self.remove(partition, &PolicySelector::Capability(grant));
        }
        removed
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};

    use super::*;
    use crate::fingerprint::ApprovalAction;
    use crate::rules::{CapabilityRule, SavedAt};

    fn account(name: &str) -> AccountId {
        AccountId::new(name).unwrap()
    }

    fn named(name: &str) -> Option<ProjectId> {
        Some(ProjectId::new(name).unwrap())
    }

    fn project(name: &str) -> ApprovalScope {
        ApprovalScope::Project { project_id: ProjectId::new(name).unwrap(), workspace_key: "wsp".to_owned() }
    }

    fn command(line: &str) -> (ApprovalFacts, CapabilityRule) {
        let facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::shell").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Shell { program: "cargo".to_owned() },
            normalized_resources: vec![line.to_owned()],
            binding_evidence_digest: None,
            workspace_directory: None,
            target_identity: None,
        };
        let rule = CapabilityRule::from(CapabilityGrant {
            action: "shell".to_owned(),
            resource: line.to_owned(),
            exact: true,
            saved_at: SavedAt::parse("2026-12-24").unwrap(),
        });
        (facts, rule)
    }

    #[test]
    fn a_rule_counts_for_its_own_account_and_project_and_is_taken_back_under_every_name() {
        let (one, other) = (account("one"), account("other"));
        let mine = partitions_of(&project("prj_1"), Some(&one), named("engine-1"));
        assert_eq!(mine.len(), 2);
        assert!(!format!("{mine:?}").contains("\"one\""), "the id stays with the host");
        let (facts, rule) = command("cargo test");
        let mut document = CapabilityRulesDocument::default();
        document.save(&mine, std::slice::from_ref(&rule)).unwrap();
        assert!(document.remembers_in(&mine, &facts));
        assert!(!document.remembers_in(&mine, &command("cargo test --all").0), "only this very command");
        for elsewhere in [
            partitions_of(&project("prj_1"), Some(&other), named("engine-1")),
            partitions_of(&project("prj_1"), None, named("engine-1")),
            partitions_of(&project("prj_2"), Some(&one), named("engine-2")),
            partitions_of(&ApprovalScope::User, Some(&one), named("engine-1")),
            Vec::new(),
        ] {
            assert!(!document.remembers_in(&elsewhere, &facts), "{elsewhere:?}");
        }

        assert_eq!(document.grants_in(&mine).len(), 1, "one rule, whatever it is kept under");
        assert!(document.take_back(&mine, "shell", "cargo test"));
        assert!(!document.take_back(&mine, "shell", "cargo test"));
        assert_eq!(document, CapabilityRulesDocument::default());
    }

    /// Ruled 2026-12-27: "always in this project" holds for its folder, and does not end when the engine calls the
    /// project something else, after the first commit or after a remote was added. The user is not asked again.
    #[test]
    fn a_rule_holds_in_its_folder_whatever_the_engine_calls_the_project_and_is_listed_and_taken_back_there() {
        let called = |name: Option<&str>| partitions_of(&project("prj_1"), None, name.and_then(named));
        let (facts, rule) = command("ls");
        let mut document = CapabilityRulesDocument::default();
        document.save(&called(Some("its-folder")), &[rule]).unwrap();
        let after = [Some("first-commit"), Some("remote"), None].map(called);
        let holds = |document: &CapabilityRulesDocument| {
            after.each_ref().map(|at| (document.remembers_in(at, &facts), document.grants_in(at).len()))
        };
        assert_eq!(holds(&document), [(true, 1); 3]);
        // A copy with the same remote has the engine's name of it, which the rule was never saved under.
        let copy = partitions_of(&project("prj_2"), None, named("remote"));
        assert!(!document.remembers_in(&copy, &facts) && document.grants_in(&copy).is_empty());
        assert!(document.take_back(&after[1], "shell", "ls"));
        assert_eq!((holds(&document), document), ([(false, 0); 3], CapabilityRulesDocument::default()));
    }

    /// Ruled 2026-12-27: it never holds for another folder. One that has the engine's name of the project as well, a
    /// copy with the same remote, asks the user itself, also about what was allowed while both were called that.
    #[test]
    fn a_rule_answers_no_request_of_another_folder_the_engine_calls_the_same() {
        let of = |folder: &str| partitions_of(&project(folder), None, named("remote"));
        let (facts, rule) = command("ls");
        let mut document = CapabilityRulesDocument::default();
        document.save(&of("prj_1"), &[rule]).unwrap();
        let resources = [String::from("ls")];
        let holds = |at: &[PolicyPartition]| {
            (document.remembers_in(at, &facts), document.remembers_action_in(at, "shell", &resources))
        };
        assert_eq!(["prj_1", "prj_2"].map(|folder| holds(&of(folder))), [(true, true), (false, false)]);
    }

    #[test]
    fn the_names_a_rule_was_saved_under_are_kept_with_it_and_go_with_the_last_rule_of_the_project() {
        let called = |name: Option<&str>| partitions_of(&project("prj_1"), None, name.and_then(named));
        let (older, newer, unknown) = (called(Some("engine-1")), called(Some("engine-2")), called(None));
        let ((_, test), (_, list)) = (command("cargo test"), command("ls"));
        let mut document = CapabilityRulesDocument::default();
        document.save(&older, std::slice::from_ref(&test)).unwrap();
        document.save(&newer, &[test, list]).unwrap();
        // Another copy of the repository has the engine's name of it, and what it allows is its own.
        let copy = partition_of(&project("prj_2"), None).unwrap();
        document.save(std::slice::from_ref(&copy), &[command("cargo test").1]).unwrap();
        // It is the file every reader of its format reads.
        document = CapabilityRulesDocument::decode(&document.encode().unwrap()).unwrap();

        let commands = |document: &CapabilityRulesDocument, at: &[PolicyPartition]| -> Vec<String> {
            document.grants_in(at).iter().map(|grant| grant.resource.clone()).collect()
        };
        for asked in [&older, &newer, &unknown] {
            assert_eq!(commands(&document, asked), ["cargo test", "ls"], "{asked:?}");
        }
        assert!(document.take_back(&unknown, "shell", "cargo test"));
        for name in older.iter().chain(&newer) {
            assert!(document.grants_for(name).iter().all(|grant| grant.resource == "ls"), "{name:?}");
        }
        assert_eq!(commands(&document, &unknown), ["ls"], "the rest stays, with its names");
        assert!(document.take_back(&unknown, "shell", "ls"));
        assert!(document.take_back(&[copy], "shell", "cargo test"));
        assert_eq!(document, CapabilityRulesDocument::default());
    }

    /// Gone under one name, a rule is not left under the other for a project nobody looks at.
    #[test]
    fn a_rule_is_taken_back_from_every_project_that_shares_a_name_with_the_engine() {
        let called = |project_id: &str, name: &str| partitions_of(&project(project_id), None, named(name));
        let shared = [("prj_1", "engine-1"), ("prj_1", "engine-2"), ("prj_2", "engine-2"), ("prj_2", "engine-3")];
        let shared = shared.into_iter().chain([("prj_3", "engine-3")]).map(|(project, name)| called(project, name));
        let (shared, apart): (Vec<_>, _) = (shared.collect(), called("prj_4", "engine-4"));
        let ((_, test), (_, list)) = (command("cargo test"), command("ls"));
        let mut document = CapabilityRulesDocument::default();
        for project in shared.iter().chain([&apart]) {
            document.save(project, std::slice::from_ref(&test)).unwrap();
        }
        document.save(&shared[4], &[list]).unwrap();
        assert!(document.take_back(&shared[0], "shell", "cargo test"));
        let commands = |at: &PolicyPartition| -> Vec<&str> {
            document.grants_for(at).iter().map(|grant| grant.resource.as_str()).collect()
        };
        for name in shared[..4].iter().flatten().filter(|name| !shared[4].contains(name)) {
            assert_eq!(commands(name), [""; 0], "{name:?}");
        }
        assert!(shared[4].iter().all(|name| commands(name) == ["ls"]) && document.named(&shared[4][0]).len() == 1);
        assert!(document.named(&shared[0][0]).is_empty(), "the names go with the last rule under any of them");
        assert!(apart.iter().all(|name| commands(name) == ["cargo test"]), "another project's stays");
        assert!(document.take_back(&shared[4], "shell", "ls") && document.take_back(&apart, "shell", "cargo test"));
        assert_eq!(document, CapabilityRulesDocument::default());
    }

    #[test]
    fn only_a_persistent_scope_is_kept_and_only_a_project_has_a_name_with_the_engine() {
        for passing in [ApprovalScope::Once, ApprovalScope::Session] {
            assert_eq!(partitions_of(&passing, None, named("engine-1")), []);
        }
        let everywhere = partition_of(&ApprovalScope::User, None).unwrap();
        assert_eq!(partitions_of(&ApprovalScope::User, None, named("engine-1")), std::slice::from_ref(&everywhere));
        let without = partitions_of(&project("prj_1"), None, None);
        assert_eq!(without, [partition_of(&project("prj_1"), None).unwrap()], "the engine has no project for it");

        let mut document = CapabilityRulesDocument::default();
        let proj_parts = partitions_of(&project("prj_1"), None, named("engine-1"));
        let user_parts = vec![everywhere];
        document.save(&proj_parts, &[command("cargo test").1]).unwrap();
        document.save(&user_parts, &[command("ls").1]).unwrap();
        let rp = RulePartitions { of_project: proj_parts.clone(), everywhere: user_parts.clone() };
        assert_eq!(rp.of(false), proj_parts.as_slice());
        assert_eq!(rp.of(true), user_parts.as_slice());
        let listed: Vec<_> = rp.listed(&document).into_iter().map(|g| (g.resource, g.is_everywhere)).collect();
        assert_eq!(listed, [(String::from("cargo test"), false), (String::from("ls"), true)]);
    }
}
