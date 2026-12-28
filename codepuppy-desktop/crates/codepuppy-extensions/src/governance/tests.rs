//! AC-14: whoever asks for an install gets the same answer.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::PackageId;

use super::*;
use crate::sha256::sha256;

#[test]
fn an_install_is_decided_by_what_is_asked_for_and_not_by_who_asks() {
    use InstallConsent as Consent;
    use InstallDecision as Decision;
    let digest = |name: &str| sha256(name.as_bytes());
    let fresh = InstallInputs {
        digest: digest("this"),
        runs_code: false,
        consent: Consent::Package,
        withdrawn: false,
        removed_since: false,
        held: None,
    };
    let held = |name: &str, consent| Some(HeldPackage { digest: digest(name), consent, is_published: true });
    let granted = held("this", McpSkillConsentState::Granted);
    let cases = [
        (fresh, Decision::Goes),
        (InstallInputs { runs_code: true, ..fresh }, Decision::AsksUser),
        (InstallInputs { runs_code: true, consent: Consent::Definition, ..fresh }, Decision::Goes),
        (InstallInputs { consent: Consent::None, ..fresh }, Decision::AsksUser),
        (InstallInputs { withdrawn: true, held: granted, ..fresh }, Decision::Withdrawn),
        (InstallInputs { removed_since: true, ..fresh }, Decision::Removed),
        // Another version of it is an update; the same one is there, unless its code still waits for the user.
        (InstallInputs { held: held("other", McpSkillConsentState::Granted), ..fresh }, Decision::Goes),
        (InstallInputs { removed_since: true, held: granted, ..fresh }, Decision::IsThere),
        (
            InstallInputs {
                runs_code: true,
                consent: Consent::Definition,
                held: held("this", McpSkillConsentState::Pending),
                ..fresh
            },
            Decision::Goes,
        ),
    ];
    for (inputs, decision) in cases {
        assert_eq!(decide_install(&inputs), decision, "{inputs:?}");
    }
    for consent in [Consent::None, Consent::Package, Consent::Definition] {
        for (runs_code, is_published) in [(false, true), (true, true), (false, false), (true, false)] {
            let held = granted.map(|held| HeldPackage { is_published, ..held });
            let again = InstallInputs { runs_code, consent, held, ..fresh };
            let decision = if is_published { Decision::IsThere } else { Decision::Unpublished };
            assert_eq!(decide_install(&again), decision, "whoever asks: {again:?}");
        }
    }
}

#[test]
fn one_package_for_two_projects_is_two_installs() {
    let subject = |project: Option<&str>, digest: &str| InstallSubject {
        id: PackageId::new("package:notes").unwrap(),
        digest: sha256(digest.as_bytes()),
        project: project.map(|path| CanonicalDirectory::new(path).unwrap()),
    };
    assert_eq!(subject(Some("/work/a"), "1"), subject(Some("/work/a"), "1"));
    let all = [subject(None, "1"), subject(Some("/work/a"), "1"), subject(Some("/work/b"), "1"), subject(None, "2")];
    assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), all.len());
}

#[test]
fn a_card_was_about_the_definition_it_names_by_its_digest() {
    let of = |definition: &str| InstallSubject {
        id: PackageId::new("package:notes").unwrap(),
        digest: sha256(definition.as_bytes()),
        project: None,
    };
    let (this, other) = (of("as offered"), of("changed since"));
    for shown in [None, Some(this.digest.to_hex()), Some(this.digest.to_prefixed())] {
        assert!(this.was_shown(shown.as_deref()), "{shown:?}");
        assert_eq!(other.was_shown(shown.as_deref()), shown.is_none(), "{shown:?}");
    }
    assert!(!this.was_shown(Some("")));
}

#[test]
fn waiting_installs_belong_to_the_account_that_asked_and_end_when_it_changes() {
    let subject = |digest: &str| InstallSubject {
        id: PackageId::new("package:notes").unwrap(),
        digest: sha256(digest.as_bytes()),
        project: None,
    };
    let (a, b, a_back) = (AccountEpoch::new(1), AccountEpoch::new(2), AccountEpoch::new(3));
    let id_a = Some(AccountId::new("acct_alice").unwrap());
    let id_b = Some(AccountId::new("acct_bob").unwrap());
    let (one, two) = (subject("1"), subject("2"));
    let mut accounts = InstallAccount::default();

    assert_eq!(accounts.relation(a, &one, a, &one), InstallRelation::SameInstall);
    assert_eq!(accounts.relation(a, &two, a, &one), InstallRelation::Different);
    assert_eq!(accounts.relation(b, &one, a, &one), InstallRelation::OtherAccount);
    assert_eq!(accounts.may_confirm(a, a), AccountStanding::Current);
    assert_eq!(accounts.may_confirm(b, a), AccountStanding::Gone);

    assert!(accounts.changed(a, None, id_a.clone(), false));
    assert!(!accounts.changed(a, None, id_a.clone(), false));
    assert_eq!(accounts.standing(a), AccountStanding::Current);
    assert!(!accounts.has_ended_notice());

    // Account changes to B while A had a waiting card: everything owned by A is gone, B sees no notice.
    assert!(accounts.changed(b, id_a.clone(), id_b.clone(), true));
    assert_eq!(accounts.standing(a), AccountStanding::Gone);
    assert_eq!(accounts.may_confirm(a, a), AccountStanding::Gone);
    assert_eq!(accounts.may_confirm(b, a), AccountStanding::Gone);
    assert_eq!(accounts.relation(a, &one, a, &one), InstallRelation::OtherAccount);
    assert_eq!(accounts.standing(b), AccountStanding::Current);
    assert!(!accounts.has_ended_notice());
    assert!(!accounts.take_ended_notice());

    // Account A signs back in under a new epoch: its old card from epoch 1 stays gone, and it is told ONCE.
    assert!(accounts.changed(a_back, id_b, id_a, false));
    assert_eq!(accounts.standing(a), AccountStanding::Gone);
    assert_eq!(accounts.may_confirm(a_back, a), AccountStanding::Gone);
    assert!(accounts.has_ended_notice());
    assert!(accounts.take_ended_notice());
    assert!(!accounts.has_ended_notice());
    assert!(!accounts.take_ended_notice());
    assert_eq!(accounts.standing(a_back), AccountStanding::Current);
}

#[test]
fn removal_tracker_distinguishes_packages_scopes_and_generations() {
    use codepuppy_contracts::entities::{InstallScope, ProjectId};

    let global_a = PackageKey { id: PackageId::new("local:aaaa").unwrap(), scope: InstallScope::Global };
    let project_a = PackageKey {
        id: PackageId::new("local:aaaa").unwrap(),
        scope: InstallScope::Project { project_id: ProjectId::new("proj-1").unwrap() },
    };
    let global_b = PackageKey { id: PackageId::new("local:bbbb").unwrap(), scope: InstallScope::Global };

    let mut tracker = RemovalTracker::default();
    let stamp_a0 = tracker.stamp(&global_a);
    let stamp_proj0 = tracker.stamp(&project_a);
    let stamp_b0 = tracker.stamp(&global_b);
    assert!(!tracker.removed_since(&global_a, stamp_a0));

    tracker.record_removal(global_a.clone());
    assert!(tracker.removed_since(&global_a, stamp_a0));
    assert!(!tracker.removed_since(&project_a, stamp_proj0), "project scope is independent of global removal");
    assert!(!tracker.removed_since(&global_b, stamp_b0), "other packages are unaffected");

    let stamp_a1 = tracker.stamp(&global_a);
    assert!(!tracker.removed_since(&global_a, stamp_a1), "a fresh request after removal sees current generation");
    tracker.record_removal(global_a.clone());
    assert!(tracker.removed_since(&global_a, stamp_a1));
}
