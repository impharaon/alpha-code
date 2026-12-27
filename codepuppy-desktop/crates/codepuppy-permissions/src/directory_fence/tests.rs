//! #1994 / R4: re-stat before any mutation, refuse a swapped target with `FingerprintMismatch`,
//! refuse protected locations, then fence grant, folder rule, record and one `once` reply.

use std::collections::BTreeMap;
use std::sync::Mutex;

use codepuppy_contracts::primitives::{AmbiguousCause, UtcTimestamp};

use super::*;
use crate::rules::{MatchPurpose, PolicySelector, RuleEffect};
use crate::tests::support::{dir, target, write_facts, writes_facts};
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
    PersistAndRevoke,
    PersistAndRefuseRevoke,
    StatMissing,
}

/// The engine ports and the directory ports, recording into one ordered log.
struct World {
    engine: Recorder,
    /// What each requested path is now.
    stats: Mutex<BTreeMap<String, DirectoryStat>>,
    fault: Mutex<DirFault>,
}

impl World {
    fn new(shown: &DirectoryTargetIdentity) -> Self {
        Self::of(std::slice::from_ref(shown))
    }

    fn of(shown: &[DirectoryTargetIdentity]) -> Self {
        let stats = shown.iter().map(|shown| (shown.requested_path.clone(), stat_of(shown))).collect();
        Self { engine: Recorder::default(), stats: Mutex::new(stats), fault: Mutex::new(DirFault::None) }
    }

    /// `requested` is something else from now on.
    fn becomes(&self, requested: &str, stat: DirectoryStat) {
        self.stats.lock().unwrap().insert(requested.to_owned(), stat);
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
        self.stats.lock().unwrap().get(requested_path).cloned().ok_or(DirectoryStatFailure::Missing)
    }

    fn grant_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        let directories: Vec<&str> = directories.iter().map(CanonicalDirectory::as_str).collect();
        self.log(format!("grant:{}", directories.join(",")));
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

    fn revoke_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        let directories: Vec<&str> = directories.iter().map(CanonicalDirectory::as_str).collect();
        self.log(format!("revoke:{}", directories.join(",")));
        match *self.fault.lock().unwrap() {
            DirFault::PersistAndRevoke => {
                return Err(MutationFailure::Ambiguous {
                    correlation_id: String::from("fence-revoke"),
                    cause: AmbiguousCause::Timeout,
                });
            }
            DirFault::PersistAndRefuseRevoke => {
                return Err(MutationFailure::definite(FenceGrantFailure::Refused));
            }
            _ => {}
        }
        Ok(())
    }

    fn persist_folder_rules(
        &self,
        _scope: &ApprovalScope,
        rules: &[CapabilityRule],
    ) -> Result<crate::partitions::AddedCapabilityRules, crate::partitions::PersistRulesFailure> {
        let selectors: Vec<_> = rules.iter().map(|rule| &rule.selector).collect();
        self.log(format!("folder-rule:{selectors:?}"));
        if matches!(
            *self.fault.lock().unwrap(),
            DirFault::PersistFolder | DirFault::PersistAndRevoke | DirFault::PersistAndRefuseRevoke
        ) {
            return Err(crate::partitions::PersistRulesFailure::Definite(StorageFailure::StorageFull));
        }
        Ok(crate::partitions::AddedCapabilityRules::default())
    }

    fn rollback_folder_rules(
        &self,
        _added: &crate::partitions::AddedCapabilityRules,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        self.log(String::from("folder-rollback"));
        Ok(())
    }
}

fn shown_target() -> DirectoryTargetIdentity {
    target("/work/repo/out", "/work/repo/out", 16_777_220, 4_200)
}

fn stat_of(shown: &DirectoryTargetIdentity) -> DirectoryStat {
    let DirectoryTargetIdentity { canonical_dir, device_id, inode_id, is_there, .. } = shown.clone();
    DirectoryStat { canonical_dir, device_id, inode_id, is_there }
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
    let data_root = dir("/Users/a/Library/Application Support/com.tide.codepuppy");
    let protected = ProtectedRoots::new(vec![data_root]).with_home(&dir("/Users/a"));
    service.decide_directory_write(&choice, &protected, &world.engine, world, &clock())
}

#[test]
fn a_grant_restats_then_grants_saves_the_folder_rule_records_and_replies_once() {
    let facts = write_facts(shown_target());
    let world = World::new(&shown_target());
    let mut service = asked(&facts, &world);
    let receipt = decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
    assert_eq!(world.calls(), ["restat", "awaiting", "grant", "folder-rule", "once", "settled"]);
    assert_eq!(receipt.fingerprint, canonical_permission_fingerprint(&facts));
    assert_eq!(receipt.scope, project());
    let saved = world.engine.calls()[3].clone();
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
        assert_eq!(world.calls(), ["restat", "awaiting", "grant", "once", "settled"], "{scope:?}: no folder rule");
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

/// AC-09: `approveRefusedWrites` of `packages/ext/src/policy/index.ts` asks for every folder a command was
/// refused in with one request.
#[test]
fn several_directories_are_opened_by_one_grant_each_as_itself_or_none_is() {
    let [one, two] = [target("/work/one", "/work/one", 1, 10), target("/work/link", "/work/two", 1, 20)];
    let both = [one.clone(), two.clone()];
    let facts = writes_facts(both.to_vec());
    let world = World::of(&both);
    let mut service = asked(&facts, &world);
    decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
    let calls = world.engine.calls();
    assert_eq!(calls[..4], ["restat:/work/one", "restat:/work/link", "awaiting:per_1", "grant:/work/one,/work/two"]);
    assert!(calls[4].contains(r#"resource: "/work/one/*""#) && calls[4].contains(r#"resource: "/work/two/*""#));
    assert!(!calls[4].contains(r#"resource: "/work/*""#), "never through the parent they share");
    assert_eq!(world.calls()[4..], ["folder-rule", "once", "settled"], "one write, one reply");

    // Whichever of them is not what the card showed, or may not be opened, none is.
    let hooks = target("/work/repo/.git/hooks", "/work/repo/.git/hooks", 1, 30);
    for shown in [[one.clone(), hooks.clone()], [hooks, one.clone()]] {
        let (facts, world) = (writes_facts(shown.to_vec()), World::of(&shown));
        let mut service = asked(&facts, &world);
        let decided = decide(&mut service, &world, &facts, &project(), "dec_1");
        assert_eq!(decided, Err(DomainError::ProtectedTarget), "{shown:?}");
        assert!(world.calls().is_empty(), "{shown:?}");
    }
    for swapped in [&one, &two] {
        let world = World::of(&both);
        let mut service = asked(&facts, &world);
        world.becomes(&swapped.requested_path, DirectoryStat { inode_id: 99, ..stat_of(swapped) });
        let decided = decide(&mut service, &world, &facts, &project(), "dec_1");
        assert_eq!(decided, Err(DomainError::FingerprintMismatch), "{swapped:?}");
        assert!(world.calls().iter().all(|call| call == "restat"), "{swapped:?}: {:?}", world.calls());
    }

    // Two paths of one real directory open it once.
    let twice = [one.clone(), target("/work/link-to-one", "/work/one", 1, 10)];
    let (facts, world) = (writes_facts(twice.to_vec()), World::of(&twice));
    let mut service = asked(&facts, &world);
    decide(&mut service, &world, &facts, &ApprovalScope::Once, "dec_1").unwrap();
    assert_eq!(world.engine.calls()[3], "grant:/work/one");
}

/// A folder the user agreed to may be there by the time the same answer is tried again. Right in the home that is
/// another thing: only what is new there is anybody's to open.
#[test]
fn a_folder_that_was_made_since_is_the_one_the_card_named_unless_it_lies_right_in_the_home() {
    let new = |path: &str| DirectoryTargetIdentity { is_there: false, ..target(path, path, 1, 10) };
    for (path, opened) in
        [("/work/new", Ok("grant:/work/new")), ("/Users/a/new", Err(DomainError::FingerprintMismatch))]
    {
        let facts = write_facts(new(path));
        let world = World::new(&new(path));
        let mut service = asked(&facts, &world);
        world.becomes(path, DirectoryStat { inode_id: 77, is_there: true, ..stat_of(&new(path)) });
        let decided = decide(&mut service, &world, &facts, &ApprovalScope::Once, "dec_1");
        assert_eq!(decided.map(|_| world.engine.calls()[2].clone()), opened.map(str::to_owned), "{path}");
    }
}

#[test]
fn a_symlink_swap_between_asked_and_decide_is_refused_before_any_mutation() {
    let facts = write_facts(shown_target());
    for swap in [
        DirectoryStat { inode_id: 4_201, ..stat_of(&shown_target()) },
        DirectoryStat { device_id: 1, ..stat_of(&shown_target()) },
        DirectoryStat { canonical_dir: dir("/etc"), ..stat_of(&shown_target()) },
        DirectoryStat { is_there: false, ..stat_of(&shown_target()) },
    ] {
        let world = World::new(&shown_target());
        let mut service = asked(&facts, &world);
        world.becomes("/work/repo/out", swap.clone());
        assert_eq!(
            decide(&mut service, &world, &facts, &project(), "dec_1"),
            Err(DomainError::FingerprintMismatch),
            "{swap:?}"
        );
        assert_eq!(world.calls(), ["restat"], "no fence, policy or engine call after a swap");
        assert!(service.snapshot().pending.contains_key(&request("per_1")));
        assert!(service.snapshot().receipts.is_empty());
        // The original identity back: the same decision completes.
        world.becomes("/work/repo/out", stat_of(&shown_target()));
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
        target("/Users/a/.config/opencode", "/Users/a/.config/opencode", 1, 1),
        target("/Users/a/plugins", "/Users/a/.opencode/plugins", 1, 1),
        target("/", "/", 1, 1),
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
    // Look-alikes are ordinary directories, and so is a folder that only holds a protected one.
    for shown in [
        target("/Users/a/.config", "/Users/a/.config", 1, 1),
        target("/Users/a/Library", "/Users/a/Library", 1, 1),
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
    service.withdraw(&request("per_1"), None);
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
        assert!(!world.calls().iter().any(|call| call == "once"), "{fault:?}: {:?}", world.calls());
        let recorded = world.calls().iter().any(|call| call == "awaiting");
        assert_eq!(recorded, fault != DirFault::StatMissing, "{fault:?}: journal written only after restat");
        let cleared = world.calls().last().map(String::as_str) == Some("cleared");
        assert_eq!(
            cleared,
            fault != DirFault::StatMissing,
            "{fault:?}: any failure before replying to the engine clears the journal"
        );
        let kept = world.calls().iter().any(|call| call.starts_with("folder-rule"));
        assert_eq!(kept, fault == DirFault::PersistFolder, "{fault:?}: no rule for a folder that did not open");
        assert!(service.snapshot().pending.contains_key(&request("per_1")));
        world.fail(DirFault::None);
        let before = world.calls().len();
        decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
        assert_eq!(&world.calls()[before..], ["restat", "awaiting", "grant", "folder-rule", "once", "settled"]);
    }
}

#[test]
fn an_unconfirmed_reply_is_reconciled_by_replying_again_only() {
    let facts = write_facts(shown_target());
    let world = World::new(&shown_target());
    *world.engine.fault.lock().unwrap() = Fault::ReplyAmbiguous;
    let mut service = asked(&facts, &world);
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::ReplyUnconfirmed));
    assert_eq!(world.calls(), ["restat", "awaiting", "grant", "folder-rule", "once"]);
    world.engine.heal();
    decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
    assert_eq!(&world.calls()[5..], ["restat", "once", "settled"], "no second grant or folder rule");
}

/// The folder was opened before the engine was answered. Nobody waits for it, so it is closed again and nothing asks.
#[test]
fn a_folder_nobody_waits_for_any_more_is_closed_again_and_its_card_goes() {
    let facts = write_facts(shown_target());
    for scope in [ApprovalScope::Once, project()] {
        let world = World::new(&shown_target());
        let mut service = asked(&facts, &world);
        *world.engine.fault.lock().unwrap() = Fault::NobodyWaits;
        assert_eq!(
            decide(&mut service, &world, &facts, &scope, "dec_1"),
            Err(DomainError::UnknownRequest),
            "{scope:?}"
        );
        assert_eq!(world.calls().last().map(String::as_str), Some("revoke"), "{scope:?}: {:?}", world.calls());
        assert_eq!(service.snapshot(), &crate::Snapshot::default(), "{scope:?}");
    }

    // It could not be closed: the card stays, because a refusal still closes it. After that nothing is left to do.
    let world = World::new(&shown_target());
    let mut service = asked(&facts, &world);
    *world.engine.fault.lock().unwrap() = Fault::NobodyWaits;
    world.fail(DirFault::PersistAndRevoke);
    let once = ApprovalScope::Once;
    assert_eq!(decide(&mut service, &world, &facts, &once, "dec_1"), Err(DomainError::ReplyRefused));
    assert!(service.snapshot().pending.contains_key(&request("per_1")));
    world.fail(DirFault::None);
    let refused = service.reject_directory_write(&request("per_1"), &fence(1), &world.engine, &world);
    assert_eq!(refused, Err(DomainError::UnknownRequest));
    assert_eq!(service.snapshot(), &crate::Snapshot::default());

    // The first reply was not confirmed, and nobody waits by the second. It may have arrived, and the call may as well
    // have been cancelled: the folder stays on record until that is known, and is closed when the engine took no answer.
    for was_taken in [true, false] {
        let world = World::new(&shown_target());
        let mut service = asked(&facts, &world);
        *world.engine.fault.lock().unwrap() = Fault::ReplyAmbiguous;
        assert_eq!(decide(&mut service, &world, &facts, &once, "dec_1"), Err(DomainError::ReplyUnconfirmed));
        *world.engine.fault.lock().unwrap() = Fault::NobodyWaits;
        assert_eq!(decide(&mut service, &world, &facts, &once, "dec_1"), Err(DomainError::UnknownRequest));
        let closed = || world.calls().iter().filter(|call| *call == "revoke").count();
        assert_eq!((closed(), service.is_in_doubt(&request("per_1"))), (0, true));
        service.looked_up(&request("per_1"), was_taken);
        service.settle_ended(&world.engine, &world);
        assert_eq!(closed(), usize::from(!was_taken), "{:?}", world.calls());
        assert_eq!(service.snapshot(), &crate::Snapshot::default());
    }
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
    let elsewhere = DirectoryStat { canonical_dir: dir("/etc"), ..stat_of(&shown_target()) };
    world.becomes("/work/repo/out", elsewhere);
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::FingerprintMismatch));
    world.becomes("/work/repo/out", stat_of(&shown_target()));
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

/// Item 9: per-project terminal fences use `folders_in` (only own project + user-global), while the
/// shared engine keeps `folders_of` and pre-call tool approval (`remembers_in` / `evaluate`) stays per project.
#[test]
fn folder_grants_stay_per_project_for_terminals_and_pre_call_tool_approval() {
    use codepuppy_contracts::entities::ProjectId;

    use crate::partitions::{partition_of, partitions_of};
    use crate::rules::{
        ExecutionContext, GovernanceMaterialized, LayerView, PolicyInputs, PolicyVerdict, TierMode, evaluate,
    };

    let mut document = CapabilityRulesDocument::default();
    let at = SavedAt::parse("2026-12-25").unwrap();
    let scope_a =
        ApprovalScope::Project { project_id: ProjectId::new("prj_a").unwrap(), workspace_key: String::from("wsp_a") };
    let scope_b =
        ApprovalScope::Project { project_id: ProjectId::new("prj_b").unwrap(), workspace_key: String::from("wsp_b") };
    let parts_a = partitions_of(&scope_a, None, Some(ProjectId::new("eng_a").unwrap()));
    let parts_b = partitions_of(&scope_b, None, Some(ProjectId::new("eng_b").unwrap()));
    let user = partition_of(&ApprovalScope::User, None).unwrap();

    let granted_a = dir("/Users/Shared/secret-a");
    let granted_user = dir("/Users/Shared/for-all");
    document.save(&parts_a, &[folder_rule(&granted_a, at.clone())]).unwrap();
    document.save(std::slice::from_ref(&user), &[folder_rule(&granted_user, at)]).unwrap();

    let mut term_a = vec![user.clone()];
    term_a.extend(parts_a.clone());
    let mut term_b = vec![user.clone()];
    term_b.extend(parts_b.clone());
    assert_eq!(document.folders_in(&term_a), vec![granted_user.clone(), granted_a.clone()]);
    assert_eq!(document.folders_in(&term_b), vec![granted_user.clone()]);
    assert_eq!(
        document.folders_of(&AccountPartition::Anonymous),
        vec![granted_a.clone(), granted_user],
        "shared engine fence still carries all projects of the account"
    );

    // Pre-call tool approval stays per project: Project A's grant never answers Project B's external write.
    let target_file = vec![String::from("/Users/Shared/secret-a/file.txt")];
    assert!(document.remembers_action_in(&parts_a, EXTERNAL_DIRECTORY_ACTION, &target_file));
    assert!(!document.remembers_action_in(&parts_b, EXTERNAL_DIRECTORY_ACTION, &target_file));
    let write_to_a = write_facts(target("/Users/Shared/secret-a/file.txt", "/Users/Shared/secret-a", 1, 7));

    let governance = GovernanceMaterialized::default();
    let rules_a: Vec<CapabilityRule> = document.grants_in(&parts_a).into_iter().cloned().map(Into::into).collect();
    let rules_b: Vec<CapabilityRule> = document.grants_in(&parts_b).into_iter().cloned().map(Into::into).collect();
    let eval_for = |rules: &[CapabilityRule]| {
        evaluate(
            &write_to_a,
            &PolicyInputs {
                governance: &governance,
                session: &[],
                project: LayerView::Rules(rules),
                user: LayerView::Absent,
                tier: TierMode::RequestApproval,
                context: ExecutionContext::Interactive,
            },
        )
        .verdict
    };
    assert!(matches!(eval_for(&rules_a), PolicyVerdict::Allow(_)), "project A pre-call write is allowed");
    assert!(matches!(eval_for(&rules_b), PolicyVerdict::Ask(_)), "project B pre-call write must still ask");
}

/// Item 11: directory-write decisions must record `AwaitingReconciliation` before granting the fence
/// or persisting folder rules, and abort before any side effect if the journal write fails.
#[test]
fn directory_write_records_decision_state_before_fence_grant_and_folder_rule() {
    let facts = write_facts(shown_target());
    let world = World::new(&shown_target());
    let mut service = asked(&facts, &world);
    decide(&mut service, &world, &facts, &project(), "dec_1").unwrap();
    assert_eq!(world.calls(), ["restat", "awaiting", "grant", "folder-rule", "once", "settled"]);

    let world = World::new(&shown_target());
    *world.engine.fault.lock().unwrap() = Fault::RecordFailed;
    let mut service = asked(&facts, &world);
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::SaveFailed));
    assert_eq!(world.calls(), ["restat", "awaiting"], "journal failure must stop before fence grant or folder rule");
    assert!(service.snapshot().pending.contains_key(&request("per_1")));
}

#[test]
fn failed_persistent_save_closes_fence_before_clearing_record_and_before_rejecting() {
    let facts = write_facts(shown_target());

    // 1) Save fails, immediate revoke succeeds: fence is closed BEFORE `cleared`, then Deny rejects cleanly.
    let world = World::new(&shown_target());
    world.fail(DirFault::PersistFolder);
    let mut service = asked(&facts, &world);
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::SaveFailed));
    assert_eq!(world.calls(), ["restat", "awaiting", "grant", "folder-rule", "revoke", "cleared"]);
    service.reject_directory_write(&request("per_1"), &fence(1), &world.engine, &world).unwrap();
    assert_eq!(&world.calls()[6..], ["rejecting", "reject", "cleared"]);

    // 2) Save fails AND immediate revoke is unconfirmed: record is NOT cleared until Deny confirms fence closed.
    let world = World::new(&shown_target());
    world.fail(DirFault::PersistAndRevoke);
    let mut service = asked(&facts, &world);
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::SaveFailed));
    assert_eq!(world.calls(), ["restat", "awaiting", "grant", "folder-rule", "revoke"]);
    assert!(service.snapshot().changes.contains_key(&request("per_1")));
    assert_eq!(
        service.reject_directory_write(&request("per_1"), &fence(1), &world.engine, &world),
        Err(DomainError::FenceGrantUnconfirmed),
        "Deny must not reply or clear record while fence close remains unconfirmed"
    );
    world.fail(DirFault::None);
    service.reject_directory_write(&request("per_1"), &fence(1), &world.engine, &world).unwrap();
    assert_eq!(&world.calls()[6..], ["revoke", "rejecting", "reject", "cleared"]);
    assert!(!service.snapshot().changes.contains_key(&request("per_1")));

    // 3) Save fails AND immediate revoke is Refused: folder stays tracked as open; first Deny while still Refused
    // fails with FenceGrantFailed without dismissing; second Deny once engine confirms close settles cleanly.
    let world = World::new(&shown_target());
    world.fail(DirFault::PersistAndRefuseRevoke);
    let mut service = asked(&facts, &world);
    assert_eq!(decide(&mut service, &world, &facts, &project(), "dec_1"), Err(DomainError::SaveFailed));
    assert!(service.snapshot().changes.contains_key(&request("per_1")));
    assert_eq!(
        service.reject_directory_write(&request("per_1"), &fence(1), &world.engine, &world),
        Err(DomainError::FenceGrantFailed),
        "Deny must not say closed when engine refused the narrower fence"
    );
    assert!(service.snapshot().pending.contains_key(&request("per_1")), "card stays open for retry");
    world.fail(DirFault::None);
    service.reject_directory_write(&request("per_1"), &fence(1), &world.engine, &world).unwrap();
    assert!(!service.snapshot().changes.contains_key(&request("per_1")));
}

#[test]
fn opened_directories_only_closes_a_folder_once_the_engine_confirms_applied() {
    let one = dir("/outside/one");
    let mut opened = OpenedDirectories::default();
    let plan = match opened.plan_open(std::slice::from_ref(&one), |_| false, |_| true) {
        OpenFencePlan::Revise(plan) => plan,
        other => panic!("expected Revise, got {other:?}"),
    };
    assert_eq!((opened.next_revision(), plan.minimal()), (1, std::slice::from_ref(&one)));
    opened.finish_open(plan, FenceRevisionOutcome::Applied);
    assert_eq!(opened.directories(), std::slice::from_ref(&one));

    // Refused close must NOT drop `one` from `directories` or `counts`: the next press must still revise!
    for unapplied in [FenceRevisionOutcome::Refused, FenceRevisionOutcome::Unconfirmed] {
        let close = match opened.plan_close(std::slice::from_ref(&one), |_| true) {
            CloseFencePlan::Revise(plan) => plan,
            CloseFencePlan::AlreadyClosed => panic!("folder must still count as open after {unapplied:?}"),
        };
        assert!(close.minimal().is_empty());
        opened.finish_close(close, unapplied);
        assert_eq!(opened.directories(), std::slice::from_ref(&one));
    }

    // Confirmed close finally drops `one`, and a further close needs no revision.
    let close = match opened.plan_close(std::slice::from_ref(&one), |_| true) {
        CloseFencePlan::Revise(plan) => plan,
        CloseFencePlan::AlreadyClosed => panic!("expected Revise until Applied"),
    };
    opened.finish_close(close, FenceRevisionOutcome::Applied);
    assert!(opened.directories().is_empty());
    assert_eq!(opened.plan_close(std::slice::from_ref(&one), |_| true), CloseFencePlan::AlreadyClosed);

    // Audit B-3: two holders opening the same folder (and subfolder) pair every opening with one release;
    // releasing the second holder commits 2 -> 1 on `AlreadyClosed`, and releasing the last holder narrows!
    let within = dir("/outside/one/within");
    let first = match opened.plan_open(std::slice::from_ref(&one), |_| false, |_| true) {
        OpenFencePlan::Revise(plan) => plan,
        other => panic!("expected Revise, got {other:?}"),
    };
    opened.finish_open(first, FenceRevisionOutcome::Applied);
    assert_eq!(opened.hold_count(&one), 1);
    assert_eq!(opened.plan_open(std::slice::from_ref(&one), |_| false, |_| true), OpenFencePlan::AlreadyOpen);
    assert_eq!(opened.hold_count(&one), 2);
    assert_eq!(opened.plan_open(std::slice::from_ref(&within), |_| false, |_| true), OpenFencePlan::AlreadyOpen);
    assert_eq!(opened.hold_count(&within), 1);

    assert_eq!(opened.plan_close(std::slice::from_ref(&one), |_| true), CloseFencePlan::AlreadyClosed);
    assert_eq!(opened.hold_count(&one), 1, "AlreadyClosed must commit the decremented hold count");
    let narrow_to_sub = match opened.plan_close(std::slice::from_ref(&one), |_| true) {
        CloseFencePlan::Revise(plan) => plan,
        CloseFencePlan::AlreadyClosed => panic!("releasing last hold on parent must narrow to remaining subfolder"),
    };
    assert_eq!(narrow_to_sub.minimal(), std::slice::from_ref(&within));
    opened.finish_close(narrow_to_sub, FenceRevisionOutcome::Applied);
    assert_eq!((opened.hold_count(&one), opened.hold_count(&within)), (0, 1));

    // Audit B-4: while the last narrowing is unconfirmed (`confirmed == None`), neither `AlreadyOpen` nor
    // `AlreadyClosed` may be returned: re-confirming current holds (`plan_open(&[])`) sends `Revise` again!
    let unconfirmed_close = match opened.plan_close(std::slice::from_ref(&within), |_| true) {
        CloseFencePlan::Revise(plan) => plan,
        CloseFencePlan::AlreadyClosed => panic!("expected Revise"),
    };
    opened.finish_close(unconfirmed_close, FenceRevisionOutcome::Unconfirmed);
    let reconfirm = match opened.plan_open(&[], |_| false, |_| true) {
        OpenFencePlan::Revise(plan) => plan,
        OpenFencePlan::AlreadyOpen => panic!("unconfirmed state must never answer AlreadyOpen"),
    };
    assert_eq!(reconfirm.minimal(), std::slice::from_ref(&within));
    opened.finish_open(reconfirm, FenceRevisionOutcome::Applied);
    assert_eq!(opened.hold_count(&within), 1);
}

#[test]
fn literal_directory_coverage_matches_whole_path_components_and_collapses_subfolders() {
    use crate::partitions::partition_of;

    for (opened, candidate, expected) in [
        ("/outside/one", "/outside/one", true),
        ("/outside/one", "/outside/one/within", true),
        ("/outside/one", "/outside/one/within/deep.txt", true),
        ("/outside/one", "/outside/one-more", false),
        ("/outside/one", "/outside", false),
        ("/outside/QA?", "/outside/QA?", true),
        ("/outside/QA?", "/outside/QA?/within", true),
        ("/outside/QA?", "/outside/QA1", false),
        ("/outside/QA?", "/outside/QA1/within", false),
        ("/outside/*", "/outside/*", true),
        ("/outside/*", "/outside/*/within", true),
        ("/outside/*", "/outside/other", false),
        ("C:\\outside\\one", "C:/outside/one/within", true),
        ("/", "/outside/one", false),
    ] {
        assert_eq!(directory_path_covers(opened, candidate), expected, "opened={opened} candidate={candidate}");
    }

    let at = SavedAt::from_utc(UtcTimestamp::from_epoch_millis(1_700_000_000_000));
    let part = partition_of(&ApprovalScope::User, None).unwrap();
    let mut doc = CapabilityRulesDocument::default();
    for path in ["/outside/one/within", "/outside/one", "/outside/QA?", "/outside/QA?/within", "/outside/QA1"] {
        doc.save(std::slice::from_ref(&part), &[folder_rule(&dir(path), at.clone())]).unwrap();
    }
    let expected = vec![dir("/outside/one"), dir("/outside/QA?"), dir("/outside/QA1")];
    assert_eq!(doc.folders_of(&AccountPartition::Anonymous), expected);
    assert_eq!(doc.folders_in(std::slice::from_ref(&part)), expected);
    assert!(doc.remembers(&part, &write_facts(target("/outside/one/within", "/outside/one/within", 1, 9))));
    assert!(!doc.remembers(&part, &write_facts(target("/outside/one-more", "/outside/one-more", 1, 9))));

    // Card resources of symlinked directory targets always name `canonical_dir`, never `requested_path`.
    let linked = DirectoryTargets::from(target("/Users/me/work/out", "/Volumes/Data/private", 7, 11));
    assert_eq!(linked.card_resources(), ["/Volumes/Data/private/*"]);
    let resolved_reads =
        canonical_folder_resources(&[String::from("/Users/me/work/out/*"), String::from("*")], |path| {
            (path == "/Users/me/work/out").then(|| dir("/Volumes/Data/private"))
        });
    assert_eq!(resolved_reads, ["/Volumes/Data/private/*", "*"]);

    // Audit A-2: a saved folder is an identity, never re-resolved; if `/outside/one` is later replaced by a
    // symlink pointing to `/outside/secret`, neither `still_opened` nor `remembers` transfers the grant.
    let replaced_stat =
        DirectoryStat { canonical_dir: dir("/outside/secret"), device_id: 1, inode_id: 99, is_there: true };
    assert_eq!(replaced_stat.still_opened("/outside/one", &ProtectedRoots::default()), None);
    assert!(!doc.remembers(&part, &write_facts(target("/outside/one/a.txt", "/outside/secret", 1, 99))));
    let now_resolved = canonical_folder_resources(&[String::from("/outside/one/*")], |path| {
        (path == "/outside/one").then(|| dir("/outside/secret"))
    });
    assert!(!doc.remembers_action(&part, EXTERNAL_DIRECTORY_ACTION, &now_resolved));
}
