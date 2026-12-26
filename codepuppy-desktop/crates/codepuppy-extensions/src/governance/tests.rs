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
    let held = |name: &str, consent| Some(HeldPackage { digest: digest(name), consent });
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
        for runs_code in [false, true] {
            let again = InstallInputs { runs_code, consent, held: granted, ..fresh };
            assert_eq!(decide_install(&again), Decision::IsThere, "whoever asks: {again:?}");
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
fn waiting_installs_belong_to_the_account_that_asked_and_end_when_it_changes() {
    let subject = |digest: &str| InstallSubject {
        id: PackageId::new("package:notes").unwrap(),
        digest: sha256(digest.as_bytes()),
        project: None,
    };
    let (a, b, a_back) = (AccountEpoch::new(1), AccountEpoch::new(2), AccountEpoch::new(3));
    let (one, two) = (subject("1"), subject("2"));
    let mut accounts = InstallAccount::default();

    assert_eq!(accounts.relation(a, &one, a, &one), InstallRelation::SameInstall);
    assert_eq!(accounts.relation(a, &two, a, &one), InstallRelation::Different);
    assert_eq!(accounts.relation(b, &one, a, &one), InstallRelation::OtherAccount);
    assert_eq!(accounts.may_confirm(a, a), AccountStanding::Current);
    assert_eq!(accounts.may_confirm(b, a), AccountStanding::Gone);

    assert!(accounts.changed(a));
    assert!(!accounts.changed(a));
    assert_eq!(accounts.standing(a), AccountStanding::Current);

    // Account changes to B: everything owned by A is gone.
    assert!(accounts.changed(b));
    assert_eq!(accounts.standing(a), AccountStanding::Gone);
    assert_eq!(accounts.may_confirm(a, a), AccountStanding::Gone);
    assert_eq!(accounts.may_confirm(b, a), AccountStanding::Gone);
    assert_eq!(accounts.relation(a, &one, a, &one), InstallRelation::OtherAccount);
    assert_eq!(accounts.standing(b), AccountStanding::Current);

    // Account A signs back in under a new epoch: its old card from epoch 1 stays gone.
    assert!(accounts.changed(a_back));
    assert_eq!(accounts.standing(a), AccountStanding::Gone);
    assert_eq!(accounts.may_confirm(a_back, a), AccountStanding::Gone);
    assert_eq!(accounts.standing(a_back), AccountStanding::Current);
}
