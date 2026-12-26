//! Egress: deny ceiling, port specificity and the exact leases to tear down on revocation or a
//! new identity. Computer use: interactive, bounded, in memory, revoked at once.

use codepuppy_contracts::entities::{AccountEpoch, WorkspaceId};
use codepuppy_contracts::ports::ManualClock;

use super::*;
use crate::rules::{RunRegistration, UnattendedConnectorPolicy, UnattendedProfile, UnattendedRun};
use crate::tests::{clock, decision, fence, request};

const PASS_MILLIS: u32 = 60_000;

fn to(host: &str, port: u16) -> EgressDestination {
    EgressDestination::new(host, port).unwrap()
}

fn site(host: &str, port: Option<u16>, effect: RuleEffect) -> EgressSiteRule {
    EgressSiteRule::new(host, port, effect).unwrap()
}

fn lease(id: u64) -> LeaseId {
    LeaseId::new(id)
}

fn admitted(policy: &mut EgressPolicy, id: u64, destination: &EgressDestination, clock: &ManualClock) -> EgressPass {
    match policy.admit(lease(id), destination, &fence(1), clock).unwrap() {
        EgressAdmission::Admitted(pass) => pass,
        other => panic!("expected a pass, got {other:?}"),
    }
}

#[test]
fn hosts_normalize_and_malformed_destinations_are_refused() {
    assert_eq!(normalize_egress_host(" Example.COM. ").unwrap(), "example.com");
    assert_eq!(normalize_egress_host("[::1]").unwrap(), "::1");
    for bad in ["", "a..b", ".example.com", "*.example.com", "a b", "x/y", "user@host"] {
        assert_eq!(normalize_egress_host(bad), Err(EgressError::InvalidHost), "{bad:?}");
    }
    assert_eq!(EgressDestination::new("example.com", 0), Err(EgressError::InvalidPort));
    assert_eq!(EgressSiteRule::new("example.com", Some(0), RuleEffect::Allow), Err(EgressError::InvalidPort));
    assert_eq!(to("API.Example.com", 443), to("api.example.com", 443));
    assert!(EgressPolicy::new(fence(1), [], 0).is_err());
}

#[test]
fn site_rules_decide_with_a_deny_ceiling_and_port_specificity() {
    let clock = clock();
    let mut policy = EgressPolicy::new(
        fence(1),
        [
            site("example.com", None, RuleEffect::Allow),
            site("example.com", Some(22), RuleEffect::Deny),
            site("locked.test", None, RuleEffect::Deny),
            site("locked.test", Some(443), RuleEffect::Allow),
            site("review.test", None, RuleEffect::Allow),
            site("review.test", Some(443), RuleEffect::Ask),
        ],
        PASS_MILLIS,
    )
    .unwrap();
    let pass = admitted(&mut policy, 1, &to("example.com", 443), &clock);
    assert_eq!(pass.basis, PassBasis::SiteRule { host: String::from("example.com"), port: None });
    assert_eq!(pass.expires_at, clock.now_utc().checked_add_millis(i64::from(PASS_MILLIS)).unwrap());
    assert_eq!(policy.admit(lease(2), &to("example.com", 22), &fence(1), &clock), Ok(EgressAdmission::Denied));
    assert_eq!(policy.admit(lease(3), &to("locked.test", 443), &fence(1), &clock), Ok(EgressAdmission::Denied));
    assert_eq!(policy.admit(lease(4), &to("review.test", 443), &fence(1), &clock), Ok(EgressAdmission::NeedsApproval));
    assert_eq!(policy.admit(lease(5), &to("unknown.test", 443), &fence(1), &clock), Ok(EgressAdmission::NeedsApproval));
    assert_eq!(policy.admit(lease(1), &to("example.com", 443), &fence(1), &clock), Err(EgressError::LeaseInUse));
    assert_eq!(policy.admit(lease(6), &to("example.com", 443), &fence(0), &clock), Err(EgressError::StaleFence));
    assert_eq!(
        policy.approve_once(lease(7), &to("locked.test", 80), decision("dec_1"), &fence(1), &clock),
        Err(EgressError::DeniedByRule)
    );
    assert_eq!(policy.passes().count(), 1, "only the admitted tunnel holds a pass");
}

#[test]
fn changing_or_revoking_a_rule_returns_exactly_the_leases_to_tear_down() {
    let clock = clock();
    let mut policy = EgressPolicy::new(fence(1), [site("example.com", None, RuleEffect::Allow)], PASS_MILLIS).unwrap();
    admitted(&mut policy, 1, &to("example.com", 443), &clock);
    admitted(&mut policy, 2, &to("example.com", 8443), &clock);
    policy.approve_once(lease(3), &to("other.test", 443), decision("dec_3"), &fence(1), &clock).unwrap();
    policy.approve_once(lease(4), &to("example.com", 9000), decision("dec_4"), &fence(1), &clock).unwrap();

    // A port-specific ask ends only the rule-based tunnel on that port.
    assert_eq!(policy.set_rule(site("example.com", Some(8443), RuleEffect::Ask)), [lease(2)]);
    // Revoking the host-wide allow ends the remaining rule-based tunnel, not approved ones.
    assert_eq!(policy.revoke_rule(&site("EXAMPLE.com", None, RuleEffect::Allow)), [lease(1)]);
    // A deny ends every tunnel to the host, approved ones included.
    assert_eq!(policy.set_rule(site("example.com", None, RuleEffect::Deny)), [lease(4)]);
    assert_eq!(policy.set_rule(site("other.test", None, RuleEffect::Allow)), Vec::<LeaseId>::new());
    // A new identity ends every pass of the old one.
    assert_eq!(policy.advance_fence(fence(2)), [lease(3)]);
    assert_eq!(policy.advance_fence(fence(2)), Vec::<LeaseId>::new());
    assert_eq!(policy.admit(lease(9), &to("other.test", 443), &fence(1), &clock), Err(EgressError::StaleFence));
}

#[test]
fn an_approval_covers_its_destination_until_its_site_is_withdrawn() {
    let clock = clock();
    let example = EgressSiteRule::whole_site("Example.com").unwrap();
    let mut policy = EgressPolicy::new(fence(1), [example.clone()], PASS_MILLIS).unwrap();
    admitted(&mut policy, 1, &to("www.example.com", 443), &clock);
    assert!(!policy.is_approved(&to("www.example.com", 443)), "a remembered site is a rule, not an approval");
    policy.approve_once(lease(2), &to("once.test", 443), decision("dec_2"), &fence(1), &clock).unwrap();
    policy.approve_once(lease(3), &to("example.com", 9000), decision("dec_3"), &fence(1), &clock).unwrap();
    assert!(policy.is_approved(&to("once.test", 443)));
    assert!(!policy.is_approved(&to("once.test", 80)), "another port was never shown");

    let mut ended = policy.withdraw_site(&example);
    ended.sort();
    assert_eq!(ended, [lease(1), lease(3)], "the rule and the approvals of the site, nothing else");
    assert!(policy.rules().is_empty() && policy.is_approved(&to("once.test", 443)));
    policy.advance_fence(fence(2));
    assert!(!policy.is_approved(&to("once.test", 443)), "an approval ends with its identity");
}

#[test]
fn passes_expire_on_the_clock_and_release_on_close() {
    let clock = clock();
    let mut policy = EgressPolicy::new(fence(1), [site("example.com", None, RuleEffect::Allow)], PASS_MILLIS).unwrap();
    admitted(&mut policy, 1, &to("example.com", 443), &clock);
    clock.advance_millis(30_000);
    admitted(&mut policy, 2, &to("example.com", 443), &clock);
    clock.advance_millis(29_999);
    assert!(policy.expire(&clock).is_empty());
    clock.advance_millis(1);
    assert_eq!(policy.expire(&clock), [lease(1)]);
    assert!(policy.release(lease(2)));
    assert!(!policy.release(lease(2)));
}

#[test]
fn site_rules_persist_as_egress_host_capability_rules() {
    let rule = site("api.example.com", Some(443), RuleEffect::Deny);
    let stored = rule.to_capability_rule();
    assert_eq!(stored.selector, PolicySelector::EgressHost { host: String::from("api.example.com"), port: Some(443) });
    assert_eq!(EgressSiteRule::from_capability_rule(&stored), Some(rule.clone()));
    let mixed = [
        stored,
        CapabilityRule { selector: PolicySelector::Global, effect: RuleEffect::Allow, binding_evidence_digest: None },
    ];
    let policy = EgressPolicy::from_capability_rules(fence(1), &mixed, PASS_MILLIS).unwrap();
    assert_eq!(policy.rules(), [rule]);
}

fn confirmation(id: &str) -> InteractiveConfirmation {
    InteractiveConfirmation { request: request("cua_1"), decision: decision(id) }
}

fn granted(
    policy: &mut ComputerUsePolicy,
    id: u64,
    kind: ComputerUseGrantKind,
    clock: &ManualClock,
) -> ComputerUseGrant {
    policy.grant(lease(id), kind, confirmation("dec_1"), &ExecutionContext::Interactive, &fence(1), clock).unwrap()
}

#[test]
fn computer_use_needs_a_person_and_a_bounded_lifetime() {
    let clock = clock();
    let mut policy = ComputerUsePolicy::new(fence(1));
    let unattended = ExecutionContext::Unattended(UnattendedRun {
        profile: UnattendedProfile::Standard,
        registration: RunRegistration::Registered,
        connector_policy: UnattendedConnectorPolicy::Allow,
    });
    let once = ComputerUseGrantKind::Once;
    assert_eq!(
        policy.grant(lease(1), once, confirmation("dec_1"), &unattended, &fence(1), &clock),
        Err(ComputerUseError::Unattended)
    );
    for lifetime_millis in [0, MAX_COMPUTER_USE_SESSION_MILLIS + 1] {
        assert_eq!(
            policy.grant(
                lease(1),
                ComputerUseGrantKind::Session { lifetime_millis },
                confirmation("dec_1"),
                &ExecutionContext::Interactive,
                &fence(1),
                &clock
            ),
            Err(ComputerUseError::InvalidLifetime)
        );
    }
    assert_eq!(
        policy.grant(lease(1), once, confirmation("dec_1"), &ExecutionContext::Interactive, &fence(0), &clock),
        Err(ComputerUseError::StaleFence)
    );
    assert_eq!(policy.grants().count(), 0, "no refused attempt leaves a grant");
    let grant = granted(&mut policy, 1, once, &clock);
    assert_eq!((grant.scope, grant.granted_at), (ComputerUseScope::Once, clock.now_utc()));
    assert_eq!(
        policy.grant(lease(1), once, confirmation("dec_2"), &ExecutionContext::Interactive, &fence(1), &clock),
        Err(ComputerUseError::LeaseInUse)
    );
}

#[test]
fn a_once_grant_is_consumed_and_a_session_grant_expires_on_the_clock() {
    let clock = clock();
    let mut policy = ComputerUsePolicy::new(fence(1));
    granted(&mut policy, 1, ComputerUseGrantKind::Once, &clock);
    assert_eq!(policy.authorize(lease(1), &fence(1), &clock), Ok(()));
    assert_eq!(policy.authorize(lease(1), &fence(1), &clock), Err(ComputerUseError::NoGrant));

    granted(&mut policy, 2, ComputerUseGrantKind::Session { lifetime_millis: 10_000 }, &clock);
    granted(&mut policy, 3, ComputerUseGrantKind::Session { lifetime_millis: 20_000 }, &clock);
    clock.advance_millis(9_999);
    assert_eq!(policy.authorize(lease(2), &fence(1), &clock), Ok(()));
    assert_eq!(policy.authorize(lease(2), &fence(0), &clock), Err(ComputerUseError::StaleFence));
    clock.advance_millis(1);
    assert_eq!(policy.authorize(lease(2), &fence(1), &clock), Err(ComputerUseError::Expired));
    assert_eq!(policy.authorize(lease(2), &fence(1), &clock), Err(ComputerUseError::NoGrant));
    clock.advance_millis(10_000);
    assert_eq!(policy.expire(&clock), [lease(3)]);
}

#[test]
fn revocation_is_immediate_and_grants_never_survive_a_restart() {
    let clock = clock();
    let mut policy = ComputerUsePolicy::new(fence(1));
    let session = ComputerUseGrantKind::Session { lifetime_millis: MAX_COMPUTER_USE_SESSION_MILLIS };
    granted(&mut policy, 1, session, &clock);
    granted(&mut policy, 2, ComputerUseGrantKind::Once, &clock);
    granted(&mut policy, 8, session, &clock);
    assert!(policy.revoke(lease(8)) && !policy.revoke(lease(8)));
    assert_eq!(policy.authorize(lease(8), &fence(1), &clock), Err(ComputerUseError::NoGrant));
    assert_eq!(policy.revoke_all_computer_use(), [lease(1), lease(2)]);
    assert_eq!(policy.authorize(lease(1), &fence(1), &clock), Err(ComputerUseError::NoGrant));

    // A new account epoch or workspace ends every grant.
    granted(&mut policy, 3, session, &clock);
    assert!(policy.on_fence_changed(fence(1)).is_empty(), "the same identity keeps its grants");
    let switched = EpochFence { account_epoch: AccountEpoch::new(5), ..fence(1) };
    assert_eq!(policy.on_fence_changed(switched.clone()), [lease(3)]);
    policy.grant(lease(4), session, confirmation("dec_4"), &ExecutionContext::Interactive, &switched, &clock).unwrap();
    let moved = EpochFence { workspace_id: Some(WorkspaceId::new("ws_2").unwrap()), ..switched.clone() };
    assert_eq!(policy.on_fence_changed(moved.clone()), [lease(4)]);

    // A locked screen ends every grant and blocks new ones until visible again.
    policy.grant(lease(5), session, confirmation("dec_5"), &ExecutionContext::Interactive, &moved, &clock).unwrap();
    assert_eq!(policy.on_screen_signal(ScreenSignal::Locked), [lease(5)]);
    assert_eq!(
        policy.grant(lease(6), session, confirmation("dec_6"), &ExecutionContext::Interactive, &moved, &clock),
        Err(ComputerUseError::ScreenUnavailable)
    );
    assert!(policy.on_screen_signal(ScreenSignal::Visible).is_empty(), "visibility restores nothing");
    policy.grant(lease(6), session, confirmation("dec_6"), &ExecutionContext::Interactive, &moved, &clock).unwrap();
    assert_eq!(policy.on_screen_signal(ScreenSignal::Occluded), [lease(6)]);
    assert_eq!(policy.authorize(lease(6), &moved, &clock), Err(ComputerUseError::ScreenUnavailable));

    // A restart starts with a fresh policy: nothing granted before it authorizes anything.
    policy.on_screen_signal(ScreenSignal::Visible);
    policy.grant(lease(7), session, confirmation("dec_7"), &ExecutionContext::Interactive, &moved, &clock).unwrap();
    let restarted = ComputerUsePolicy::new(moved.clone());
    assert_eq!(restarted.grants().count(), 0);
    let mut restarted = restarted;
    assert_eq!(restarted.authorize(lease(7), &moved, &clock), Err(ComputerUseError::NoGrant));
}

#[test]
fn session_indexed_computer_use_grants_isolate_chats_prefer_session_scope_and_revoke_cleanly() {
    let clock = clock();
    let mut grants = ComputerUseGrants::new(fence(1));
    let (ses_a, ses_b) = (SessionId::new("ses_a").unwrap(), SessionId::new("ses_b").unwrap());

    assert_eq!(grants.authorize(&ses_a, &clock), Err(ComputerUseError::NoGrant));
    let once_lease = grants.grant(&ses_a, &ApprovalScope::Once, confirmation("d1"), &fence(1), &clock).unwrap();
    assert!(once_lease.is_some());
    assert!(!grants.session_allowed(&ses_a, &clock));
    assert_eq!(grants.authorize(&ses_b, &clock), Err(ComputerUseError::NoGrant), "isolated per chat");
    assert_eq!(grants.authorize(&ses_a, &clock), Ok(()));
    assert_eq!(grants.authorize(&ses_a, &clock), Err(ComputerUseError::NoGrant), "once is consumed");

    // Session grant takes precedence over an unconsumed Once grant and deduplicates repeated grants.
    grants.grant(&ses_a, &ApprovalScope::Once, confirmation("d2"), &fence(1), &clock).unwrap();
    let ses_lease = grants.grant(&ses_a, &ApprovalScope::Session, confirmation("d3"), &fence(1), &clock).unwrap();
    assert!(ses_lease.is_some() && grants.session_allowed(&ses_a, &clock));
    assert_eq!(grants.grant(&ses_a, &ApprovalScope::Session, confirmation("d4"), &fence(1), &clock), Ok(None));
    assert_eq!((grants.authorize(&ses_a, &clock), grants.authorize(&ses_a, &clock)), (Ok(()), Ok(())));

    // Explicit lease rollback, emergency stop, screen lock and fence advance end grants immediately.
    let rolled_back =
        grants.grant(&ses_b, &ApprovalScope::Session, confirmation("d5"), &fence(1), &clock).unwrap().unwrap();
    assert!(grants.revoke(rolled_back) && !grants.session_allowed(&ses_b, &clock));
    assert_eq!(grants.stop(), 2);
    assert!(!grants.session_allowed(&ses_a, &clock));

    grants.grant(&ses_a, &ApprovalScope::Session, confirmation("d6"), &fence(1), &clock).unwrap();
    assert_eq!(grants.screen(ScreenSignal::Locked), 1);
    assert_eq!(grants.screen(ScreenSignal::Visible), 0);
    grants.grant(&ses_a, &ApprovalScope::Session, confirmation("d7"), &fence(1), &clock).unwrap();
    assert_eq!(grants.fence_changed(&fence(2)), 1);
    assert_eq!(grants.authorize(&ses_a, &clock), Err(ComputerUseError::NoGrant));
}
