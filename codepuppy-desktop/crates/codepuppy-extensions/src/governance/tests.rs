//! AC-14: one projection decides every package's runtime state; uncommitted and quarantined
//! packages never reach the engine.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{PackageId, ProjectId};
use codepuppy_contracts::primitives::UtcTimestamp;

use super::*;
use crate::sha256::sha256;

fn installed(name: &str, scope: InstallScope, enabled: bool) -> InstalledPackage {
    InstalledPackage {
        id: PackageId::new(format!("opencode:{name}")).unwrap(),
        scope,
        content: ContentDigest::new(sha256(name.as_bytes())),
        enabled,
    }
}

fn ready(package: InstalledPackage) -> PackageRuntimeInputs {
    PackageRuntimeInputs {
        loaded: Some(package.content),
        package,
        commit: LedgerCommit::Committed,
        trust: ProjectTrustState::NotRequired,
        consent: McpSkillConsentState::NotRequired,
        quarantine: QuarantineState::Clear,
        connector: ConnectorHealth::NotApplicable,
    }
}

fn project() -> InstallScope {
    InstallScope::Project { project_id: ProjectId::new("prj_1").unwrap() }
}

#[test]
fn uncommitted_and_quarantined_packages_are_excluded_from_the_runtime() {
    let active = ready(installed("active", InstallScope::Global, true));
    let mut uncommitted = ready(installed("prepared", InstallScope::Global, true));
    uncommitted.commit = LedgerCommit::Uncommitted;
    let mut tripped = ready(installed("tripped", InstallScope::Global, true));
    tripped.quarantine = QuarantineState::Tripped {
        reason: TripReason::RepeatedCrashThreshold,
        tripped_at: UtcTimestamp::from_epoch_millis(1),
        attempts: 2,
    };
    let projection = project_runtime(&[tripped.clone(), uncommitted.clone(), active.clone()]);
    assert_eq!(projection.runtime_packages(), vec![&active.package]);
    assert_eq!(projection.state_of(&uncommitted.package), None, "an uncommitted row does not exist for readers");
    assert_eq!(
        projection.state_of(&tripped.package),
        Some(PackageRuntimeState::Quarantined(TripReason::RepeatedCrashThreshold))
    );
}

#[test]
fn each_gate_maps_to_one_state_in_a_fixed_precedence() {
    let base = ready(installed("p", project(), true));
    let mut cases: Vec<(PackageRuntimeInputs, PackageRuntimeState)> = Vec::new();

    let mut disabled = base.clone();
    disabled.package.enabled = false;
    disabled.quarantine = QuarantineState::Tripped {
        reason: TripReason::ImportCrash,
        tripped_at: UtcTimestamp::from_epoch_millis(1),
        attempts: 1,
    };
    cases.push((disabled, PackageRuntimeState::Disabled));

    let mut untrusted = base.clone();
    untrusted.trust = ProjectTrustState::Undecided;
    untrusted.connector = ConnectorHealth::NeedsAuth;
    cases.push((untrusted, PackageRuntimeState::NeedsConsent));

    let mut denied = base.clone();
    denied.trust = ProjectTrustState::Trusted;
    denied.consent = McpSkillConsentState::Denied;
    cases.push((denied, PackageRuntimeState::NeedsConsent));

    let mut auth = base.clone();
    auth.trust = ProjectTrustState::Trusted;
    auth.connector = ConnectorHealth::NeedsAuth;
    cases.push((auth, PackageRuntimeState::NeedsAuth));

    let mut reload = base.clone();
    reload.trust = ProjectTrustState::Trusted;
    reload.loaded = Some(ContentDigest::new(sha256(b"older")));
    cases.push((reload, PackageRuntimeState::PendingReload));

    let mut active = base.clone();
    active.trust = ProjectTrustState::Trusted;
    active.consent = McpSkillConsentState::Granted;
    active.connector = ConnectorHealth::Connected;
    cases.push((active, PackageRuntimeState::Active));

    for (inputs, expected) in cases {
        assert_eq!(project_package_state(&inputs), Some(expected), "{inputs:?}");
        // One that waits for a sign-in runs: what of it does not wait is there, and its service is asked for it.
        let is_out_of_use = matches!(
            expected,
            PackageRuntimeState::Disabled | PackageRuntimeState::NeedsConsent | PackageRuntimeState::Quarantined(_)
        );
        let projection = project_runtime(std::slice::from_ref(&inputs));
        assert_eq!(projection.runtime_packages().is_empty(), is_out_of_use, "{inputs:?}");
    }

    let global_ignores_project_trust =
        PackageRuntimeInputs { trust: ProjectTrustState::Denied, ..ready(installed("g", InstallScope::Global, true)) };
    assert_eq!(project_package_state(&global_ignores_project_trust), Some(PackageRuntimeState::Active));
}

#[test]
fn a_pending_reload_is_handed_to_the_next_generation_and_the_order_is_stable() {
    let mut pending = ready(installed("b", InstallScope::Global, true));
    pending.loaded = None;
    let project_row = ready(installed("a", project(), true));
    let mut trusted_project = project_row.clone();
    trusted_project.trust = ProjectTrustState::Trusted;
    let global_a = ready(installed("a", InstallScope::Global, true));
    let projection = project_runtime(&[pending.clone(), trusted_project.clone(), global_a.clone()]);
    let ids: Vec<&InstalledPackage> = projection.packages.iter().map(|row| &row.package).collect();
    assert_eq!(ids, vec![&global_a.package, &trusted_project.package, &pending.package]);
    assert_eq!(projection.runtime_packages().len(), 3);
    assert_eq!(projection.state_of(&pending.package), Some(PackageRuntimeState::PendingReload));
}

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
