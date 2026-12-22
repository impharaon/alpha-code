//! #1994 / R4: re-stat before any mutation, refuse a swapped target with `FingerprintMismatch`,
//! refuse protected locations, then fence grant, folder rule, record and one `once` reply.

use std::sync::Mutex;

use codepuppy_contracts::primitives::{AmbiguousCause, UtcTimestamp};

use super::*;
use crate::rules::{MatchPurpose, PolicySelector, RuleEffect};
use crate::tests::support::{dir, target, write_facts};
use crate::tests::{Fault, Recorder, clock, decision, fence, project, request};
use crate::{Command, RequestKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DirFault {
    #[default]
    None,
    GrantDefinite,
    GrantUnfenced,
    GrantAmbiguous,
    PersistFolder,
    StatMissing,
}

/// The engine ports and the directory ports, recording into one ordered log.
struct World {
    engine: Recorder,
    stat: Mutex<DirectoryStat>,
    fault: Mutex<DirFault>,
}

impl World {
    fn new(shown: &DirectoryTargetIdentity) -> Self {
        Self {
            engine: Recorder::default(),
            stat: Mutex::new(DirectoryStat {
                canonical_dir: shown.canonical_dir.clone(),
                device_id: shown.device_id,
                inode_id: shown.inode_id,
            }),
            fault: Mutex::new(DirFault::None),
        }
    }

    fn log(&self, call: String) {
        self.engine.calls.lock().unwrap().push(call);
    }

    fn calls(&self) -> Vec<String> {
        self.engine.calls().iter().map(|call| call.split(':').next().unwrap().to_owned()).collect()
    }

    fn fail(&self, fault: DirFault) {
        *self.fault.lock().unwrap() = fault;
    }
}

impl DirectoryApprovalPorts for World {
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        self.log(format!("restat:{requested_path}"));
        if *self.fault.lock().unwrap() == DirFault::StatMissing {
            return Err(DirectoryStatFailure::Missing);
        }
        Ok(self.stat.lock().unwrap().clone())
    }

    fn grant_fence_directory(
        &self,
        directory: &CanonicalDirectory,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        self.log(format!("grant:{}", directory.as_str()));
        match *self.fault.lock().unwrap() {
            DirFault::GrantDefinite => Err(MutationFailure::definite(FenceGrantFailure::Refused)),
            DirFault::GrantUnfenced => Err(MutationFailure::definite(FenceGrantFailure::NoFence)),
            DirFault::GrantAmbiguous => Err(MutationFailure::Ambiguous {
                correlation_id: String::from("fence"),
                cause: AmbiguousCause::Timeout,
            }),
            _ => Ok(()),
        }
    }

    fn persist_folder_rule(
        &self,
        _scope: &ApprovalScope,
        rule: &CapabilityRule,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        self.log(format!("folder-rule:{:?}", rule.selector));
        if *self.fault.lock().unwrap() == DirFault::PersistFolder {
            return Err(MutationFailure::definite(StorageFailure::StorageFull));
        }
        Ok(())
    }
}

fn shown_target() -> DirectoryTargetIdentity {
    target("/work/repo/out", "/work/repo/out", 16_777_220, 4_200)
}

/// A service with request `per_1` shown with the fingerprint of `facts`.
fn asked(facts: &ApprovalFacts, world: &World) -> PermissionsService {
    let mut service = PermissionsService::new(fence(1));
    let command = Command::Asked {
        request: request("per_1"),
        fingerprint: canonical_permission_fingerprint(facts),
        fence: fence(1),
        kind: RequestKind::DirectoryWrite,
    };
    service.handle(command, &world.engine, &clock()).unwrap();
    service
}

fn decide(
    service: &mut PermissionsService,
    world: &World,
    facts: &ApprovalFacts,
    scope: &ApprovalScope,
    id: &str,
) -> Result<ApprovalReceipt, DomainError> {
    let request = request("per_1");
    let decision = decision(id);
    let fence = fence(1);
    let choice = DirectoryWriteDecision { request: &request, decision: &decision, facts, scope, fence: &fence };
    let protected = ProtectedRoots::new(vec![dir("/Users/a/Library/Application Support/com.tide.codepuppy")]);
    service.decide_directory_write(&choice, &protected, &world.engine, world, &clock())
}

#[test]
fn a_grant_restats_then_grants_saves_the_folder_rule_records_and_replies_once() {
    let facts = write_facts(shown_target());
    let world = World::new(&shown_target());
    let mut service = asked(&facts, &world);
    let receipt = decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
    assert_eq!(world.calls(), ["restat", "grant", "folder-rule", "awaiting", "once", "settled"]);
    assert_eq!(receipt.fingerprint, canonical_permission_fingerprint(&facts));
    assert_eq!(receipt.scope, project());
    let saved = world.engine.calls()[2].clone();
    // Saved as V1 does: the engine's `external_directory` action for the folder and below.
    assert!(
        saved.contains(r#"action: "external_directory""#) && saved.contains(r#"resource: "/work/repo/out/*""#),
        "{saved}"
    );
    assert!(saved.contains(r#"saved_at: SavedAt("2023-11-14T22:13:20.000Z")"#), "{saved}");
    // The replay returns the receipt and touches nothing.
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Ok(receipt));
    assert_eq!(world.calls().len(), 6);

    for scope in [ApprovalScope::Once, ApprovalScope::Session] {
        let world = World::new(&shown_target());
        let mut service = asked(&facts, &world);
        decide(&mut service, &world, &facts, &scope, "dec_1").unwrap();
        assert_eq!(world.calls(), ["restat", "grant", "awaiting", "once", "settled"], "{scope:?}: no folder rule");
    }
    let rule = folder_rule(&dir("/work/repo"), SavedAt::from_utc(UtcTimestamp::UNIX_EPOCH));
    assert_eq!(rule.effect, RuleEffect::Allow);
    let PolicySelector::Capability(grant) = &rule.selector else { panic!("{rule:?}") };
    assert_eq!(
        (grant.action.as_str(), grant.resource.as_str(), grant.exact),
        ("external_directory", "/work/repo/*", false)
    );
    // It grants writes into the folder and below, never into a sibling sharing its prefix.
    let below = write_facts(target("/work/repo/out/deep", "/work/repo/out/deep", 1, 2));
    let beside = write_facts(target("/work/repo2", "/work/repo2", 1, 2));
    assert!(rule.selector.matches(&write_facts(target("/work/repo", "/work/repo", 1, 2)), MatchPurpose::Grant));
    assert!(rule.selector.matches(&below, MatchPurpose::Grant));
    assert!(!rule.selector.matches(&beside, MatchPurpose::Grant));
}

#[test]
fn a_symlink_swap_between_asked_and_decide_is_refused_before_any_mutation() {
    let facts = write_facts(shown_target());
    for swap in [
        DirectoryStat { canonical_dir: dir("/work/repo/out"), device_id: 16_777_220, inode_id: 4_201 },
        DirectoryStat { canonical_dir: dir("/work/repo/out"), device_id: 1, inode_id: 4_200 },
        DirectoryStat { canonical_dir: dir("/etc"), device_id: 16_777_220, inode_id: 4_200 },
    ] {
        let world = World::new(&shown_target());
        let mut service = asked(&facts, &world);
        *world.stat.lock().unwrap() = swap.clone();
        assert_eq!(
            decide(&mut service, &world, &facts, &project(), "dec_1"),
            Err(DomainError::FingerprintMismatch),
            "{swap:?}"
        );
        assert_eq!(world.calls(), ["restat"], "no fence, policy or engine call after a swap");
        assert!(service.snapshot().pending.contains_key(&request("per_1")));
        assert!(service.snapshot().receipts.is_empty());
        // The original identity back: the same decision completes.
        *world.stat.lock().unwrap() =
            DirectoryStat { canonical_dir: dir("/work/repo/out"), device_id: 16_777_220, inode_id: 4_200 };
        decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
    }

    // Facts whose identity differs from the shown ones fail the fingerprint with no call at all.
    let world = World::new(&shown_target());
    let mut service = asked(&facts, &world);
    let drifted = write_facts(DirectoryTargetIdentity { inode_id: 9, ..shown_target() });
    assert_eq!(decide(&mut service, &world, &drifted, &project(), "dec_1"), Err(DomainError::FingerprintMismatch));
    assert!(world.calls().is_empty());
}

#[test]
fn protected_locations_are_refused_whatever_the_scope() {
    let protected = [
        target("/work/repo/.git/hooks", "/work/repo/.git/hooks", 1, 1),
        target("/work/repo/.git", "/work/repo/.git", 1, 1),
        target("/work/repo/.git/config", "/work/repo/.git", 1, 1),
        target("/Users/a/data", "/Users/a/Library/Application Support/com.tide.codepuppy/state", 1, 1),
        target("/Users/a", "/Users/a", 1, 1),
        DirectoryTargetIdentity { is_protected_subpath: true, ..shown_target() },
    ];
    for shown in protected {
        for scope in [ApprovalScope::Once, project()] {
            let facts = write_facts(shown.clone());
            let world = World::new(&shown);
            let mut service = asked(&facts, &world);
            assert_eq!(
                decide(&mut service, &world, &facts, &scope, "dec_1"),
                Err(DomainError::ProtectedTarget),
                "{shown:?}"
            );
            assert!(world.calls().is_empty(), "{shown:?}: refused before any port call");
        }
    }
    // Look-alikes are ordinary directories.
    for shown in [
        target("/work/repo/.github", "/work/repo/.github", 1, 1),
        target("/work/repo/.git-old", "/work/repo/.git-old", 1, 1),
    ] {
        let facts = write_facts(shown.clone());
        let world = World::new(&shown);
        let mut service = asked(&facts, &world);
        assert!(decide(&mut service, &world, &facts, &project(), "dec_1").is_ok(), "{shown:?}");
    }
}

#[test]
fn a_path_stands_where_the_nearest_root_around_it_puts_it() {
    let protected = ProtectedRoots::new(vec![dir("/Users/a/data")]);
    let writable = [dir("/Users/a/work"), dir("/Users/a/data/scratch")];
    for (path, standing) in [
        ("/Users/a/work", WriteStanding::Writable),
        ("/Users/a/work/src/new.rs", WriteStanding::Writable),
        ("/Users/a/data/scratch/x", WriteStanding::Writable),
        ("/Users/a/data", WriteStanding::Protected),
        ("/Users/a/data/state/x", WriteStanding::Protected),
        ("/Users/a/work/.git/hooks", WriteStanding::Protected),
        ("/Users/a", WriteStanding::AroundProtected),
        ("/", WriteStanding::AroundProtected),
        ("/Users/a/workshop", WriteStanding::Outside),
        ("/Users/ab", WriteStanding::Outside),
    ] {
        assert_eq!(protected.standing(path, &writable), standing, "{path}");
    }
}

#[test]
fn a_directory_decision_ends_as_its_card_can_say() {
    use DirectoryWriteApprovalResult as Ended;
    let ended = |fault: DirFault, facts: &ApprovalFacts| {
        let world = World::new(&shown_target());
        world.fail(fault);
        let mut service = asked(&write_facts(shown_target()), &world);
        Ended::of(&decide(&mut service, &world, facts, &project(), "dec_1"))
    };
    let shown = write_facts(shown_target());
    let swapped = write_facts(target("/work/repo/out", "/work/repo/out", 16_777_220, 4_201));
    assert_eq!(ended(DirFault::None, &shown), Ended::Granted);
    assert_eq!(ended(DirFault::None, &swapped), Ended::Conflict, "not the directory the card showed");
    assert_eq!(ended(DirFault::StatMissing, &shown), Ended::Conflict);
    assert_eq!(ended(DirFault::GrantUnfenced, &shown), Ended::NoFence);
    assert_eq!(ended(DirFault::PersistFolder, &shown), Ended::Failed(DirectoryWriteFailure::GrantFailed));
    assert_eq!(Ended::of(&Err(DomainError::ProtectedTarget)), Ended::Failed(DirectoryWriteFailure::Protected));

    let world = World::new(&shown_target());
    let mut service = asked(&shown, &world);
    service.handle(Command::Withdrawn(request("per_1")), &world.engine, &clock()).unwrap();
    assert_eq!(Ended::of(&decide(&mut service, &world, &shown, &project(), "dec_1")), Ended::Expired);
    assert!(world.calls().is_empty(), "nothing is granted for a request nobody waits for");
}

#[test]
fn fence_and_folder_rule_failures_release_nothing_and_a_retry_starts_over() {
    let facts = write_facts(shown_target());
    for (fault, error) in [
        (DirFault::GrantDefinite, DomainError::FenceGrantFailed),
        (DirFault::GrantUnfenced, DomainError::NoFence),
        (DirFault::GrantAmbiguous, DomainError::FenceGrantUnconfirmed),
        (DirFault::PersistFolder, DomainError::SaveFailed),
        (DirFault::StatMissing, DomainError::TargetUnavailable),
    ] {
        let world = World::new(&shown_target());
        world.fail(fault);
        let mut service = asked(&facts, &world);
        assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(error), "{fault:?}");
        assert!(
            !world.calls().iter().any(|call| call == "once" || call == "awaiting"),
            "{fault:?}: {:?}",
            world.calls()
        );
        assert!(service.snapshot().pending.contains_key(&request("per_1")));
        world.fail(DirFault::None);
        let before = world.calls().len();
        decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
        assert_eq!(&world.calls()[before..], ["restat", "grant", "folder-rule", "awaiting", "once", "settled"]);
    }
}

#[test]
fn an_unconfirmed_reply_is_reconciled_by_replying_again_only() {
    let facts = write_facts(shown_target());
    let world = World::new(&shown_target());
    *world.engine.fault.lock().unwrap() = Fault::ReplyAmbiguous;
    let mut service = asked(&facts, &world);
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::ReplyUnconfirmed));
    assert_eq!(world.calls(), ["restat", "grant", "folder-rule", "awaiting", "once"]);
    world.engine.heal();
    decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
    assert_eq!(&world.calls()[5..], ["restat", "once", "settled"], "no second grant or folder rule");
}

#[test]
fn a_request_without_a_directory_target_is_not_decided_here() {
    let facts = ApprovalFacts { target_identity: None, ..write_facts(shown_target()) };
    let world = World::new(&shown_target());
    let mut service = asked(&facts, &world);
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::NotADirectoryTarget));
    assert!(world.calls().is_empty());
}

#[test]
fn a_directory_write_cannot_be_decided_through_the_generic_path() {
    let facts = write_facts(shown_target());
    let world = World::new(&shown_target());
    let mut service = asked(&facts, &world);
    assert!(service.snapshot().directory_writes.contains(&request("per_1")));
    // The shown fingerprint is all the generic path needs; it must not skip the re-stat.
    for scope in [ApprovalScope::Once, project()] {
        let bypass = Command::Decide {
            request: request("per_1"),
            decision: decision("dec_bypass"),
            fingerprint: canonical_permission_fingerprint(&facts),
            scope,
            fence: fence(1),
        };
        assert_eq!(service.handle(bypass, &world.engine, &clock()), Err(DomainError::DirectoryWriteNeedsIdentityCheck));
    }
    assert!(world.calls().is_empty(), "no persist, record or reply: {:?}", world.calls());
    assert!(service.snapshot().pending.contains_key(&request("per_1")));
    // A swapped target is still caught on the only path that decides it.
    *world.stat.lock().unwrap() = DirectoryStat { canonical_dir: dir("/etc"), device_id: 16_777_220, inode_id: 4_200 };
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::FingerprintMismatch));
    *world.stat.lock().unwrap() =
        DirectoryStat { canonical_dir: dir("/work/repo/out"), device_id: 16_777_220, inode_id: 4_200 };
    let receipt = decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
    assert!(service.snapshot().directory_writes.is_empty(), "settled requests drop their tag");
    // Replaying the settled decision through either path returns the receipt and sends nothing.
    let replay = Command::Decide {
        request: request("per_1"),
        decision: decision("dec_1"),
        fingerprint: canonical_permission_fingerprint(&facts),
        scope: project(),
        fence: fence(1),
    };
    let before = world.calls().len();
    assert_eq!(service.handle(replay, &world.engine, &clock()), Ok(Some(receipt)));
    assert_eq!(world.calls().len(), before);
}

#[test]
fn a_generic_request_is_not_decided_as_a_directory_write_and_rejects_drop_the_tag() {
    // Asked as an ordinary request: carrying directory facts afterwards does not turn it into one.
    let facts = write_facts(shown_target());
    let world = World::new(&shown_target());
    let mut service = PermissionsService::new(fence(1));
    let generic = Command::Asked {
        request: request("per_1"),
        fingerprint: canonical_permission_fingerprint(&facts),
        fence: fence(1),
        kind: RequestKind::Generic,
    };
    service.handle(generic, &world.engine, &clock()).unwrap();
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::NotADirectoryTarget));
    assert!(world.calls().is_empty());

    // A rejected or fenced-out directory write leaves no tag behind.
    let mut service = asked(&facts, &world);
    service.handle(Command::Reject { request: request("per_1"), fence: fence(1) }, &world.engine, &clock()).unwrap();
    assert!(service.snapshot().directory_writes.is_empty());
    let mut service = asked(&facts, &world);
    service.handle(Command::FenceAdvanced(fence(2)), &world.engine, &clock()).unwrap();
    assert!(service.snapshot().directory_writes.is_empty() && service.snapshot().pending.is_empty());
}
