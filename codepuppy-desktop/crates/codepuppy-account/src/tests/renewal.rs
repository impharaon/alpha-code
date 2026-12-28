//! When a renewal ahead of the end of the credentials is due.

use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};

use super::{Harness, at, harness, identity, issued};
use crate::CredentialTable;
use crate::renewal::RenewalPlan;
use crate::service::{RefreshFailure, RenewalAction, RenewalOutcome, RestoredAccount, StoredAuth};

const SECOND: u32 = 1_000;
const MINUTE: u32 = 60 * SECOND;

/// How long it takes until a renewal is due, looked at every second.
fn due_after(h: &Harness) -> u32 {
    let mut waited = 0;
    while h.service.renewal_due().is_none() {
        h.clock.advance_millis(SECOND);
        waited += SECOND;
        assert!(waited < 24 * 60 * MINUTE, "nothing is ever due");
    }
    waited
}

/// The renewal that is due is asked for and ends with `outcome`.
fn renews(h: &Harness, outcome: RenewalOutcome) {
    let (epoch, held) = h.service.renewal_due().expect("one is due");
    let begun = h.service.begin_or_join_renewal(epoch, held).unwrap();
    let RenewalAction::Initiate { ticket_id, .. } = begun else { panic!("{begun:?}") };
    assert_eq!(h.service.renewal_due(), None, "one is on its way");
    h.service.settle_renewal(ticket_id, epoch, outcome).unwrap();
}

fn renewed_for(lifetime: u32) -> RenewalOutcome {
    RenewalOutcome::Renewed { credentials: issued("next", at(i64::from(lifetime)), true), discovery: None }
}

fn unanswered() -> RenewalOutcome {
    let (correlation_id, cause) = (String::from("renewal"), AmbiguousCause::Transport);
    RenewalOutcome::Failed(MutationFailure::Ambiguous { correlation_id, cause })
}

fn useless() -> RenewalOutcome {
    RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::UnusableResponse))
}

/// Signed in with credentials that live a quarter of an hour, as they do in production, once their renewal is due.
fn due() -> Harness {
    let h = harness();
    assert_eq!(h.service.renewal_due(), None, "nobody is signed in");
    h.sign_in("a", None);
    assert_eq!(due_after(&h), 10 * MINUTE);
    h
}

#[test]
fn credentials_are_renewed_five_minutes_ahead_and_short_lived_ones_after_two_thirds_of_their_life() {
    let h = due();
    renews(&h, renewed_for(60 * MINUTE));
    assert_eq!(due_after(&h), 55 * MINUTE);
    renews(&h, renewed_for(6 * MINUTE));
    assert_eq!(due_after(&h), 4 * MINUTE);
    h.service.sign_out();
    h.clock.advance_millis(60 * MINUTE);
    assert_eq!(h.service.renewal_due(), None, "nobody is signed in any more");
}

#[test]
fn a_stored_sign_in_is_renewed_five_minutes_ahead_and_at_once_when_it_ended_or_nobody_knows_its_age() {
    // The clock was set back by an hour and more since the last one was received.
    for (received_at, lifetime, waits) in [(-180, 720, 4 * MINUTE), (-900, 840, 0), (4_000, 900, 0)] {
        let h = harness();
        let auth = StoredAuth {
            epoch: h.service.current_epoch(),
            identity: identity("a"),
            edition: None,
            table: CredentialTable::from_issued(issued("a", at(lifetime * 1_000), true), at(received_at * 1_000))
                .unwrap(),
        };
        h.service.restore_signed_in(RestoredAccount { auth: Some(auth), ..RestoredAccount::default() });
        assert_eq!(due_after(&h), waits);
    }
}

#[test]
fn an_issuer_that_does_not_answer_is_asked_again_after_half_a_minute() {
    let h = due();
    for _ in 0..3 {
        renews(&h, unanswered());
        assert_eq!(due_after(&h), 30 * SECOND);
    }
    h.clock.advance_millis(60 * MINUTE);
    renews(&h, unanswered());
    assert_eq!(due_after(&h), 30 * SECOND, "nor does it matter that they ended");
}

/// The calls wait only while there is nothing left to go on with and the issuer gave no other.
#[test]
fn calls_wait_for_credentials_from_a_renewal_in_vain_after_their_end_until_the_next_one_comes() {
    for in_vain in [unanswered as fn() -> RenewalOutcome, useless] {
        let h = due();
        renews(&h, in_vain());
        assert!(!h.service.waits_for_credentials(), "they are good for another five minutes");
        h.clock.advance_millis(5 * MINUTE);
        assert!(h.service.waits_for_credentials());
        renews(&h, renewed_for(15 * MINUTE));
        assert!(!h.service.waits_for_credentials());
        h.clock.advance_millis(60 * MINUTE);
        assert!(!h.service.waits_for_credentials(), "nobody has asked in vain for the ones after them");
        h.service.sign_out();
        assert!(!h.service.waits_for_credentials());
    }
}

/// An issuer like that was once asked for ever, every half minute.
#[test]
fn an_issuer_that_is_of_no_use_is_asked_once_more_at_the_end_and_then_every_quarter_of_an_hour() {
    let h = due();
    renews(&h, useless());
    assert_eq!(due_after(&h), 5 * MINUTE, "they end now");
    for _ in 0..3 {
        renews(&h, useless());
        assert_eq!(due_after(&h), 15 * MINUTE);
    }
    renews(&h, unanswered());
    assert_eq!(due_after(&h), 30 * SECOND, "it was the network this time");
    renews(&h, renewed_for(10 * SECOND));
    assert_eq!(due_after(&h), 15 * MINUTE + 10 * SECOND, "used up before anybody could renew them");
    renews(&h, renewed_for(15 * MINUTE));
    assert_eq!(due_after(&h), 10 * MINUTE);
}

#[test]
fn another_sign_in_does_not_wait_for_what_the_one_before_was_answered() {
    let h = due();
    renews(&h, useless());
    h.sign_in("b", None);
    assert_eq!(due_after(&h), 10 * MINUTE);
}

#[test]
fn a_clock_that_was_set_back_puts_no_renewal_off() {
    let mut plan = RenewalPlan::default();
    plan.asked(at(600_000));
    assert!(!plan.is_due(at(620_000), at(900_000)), "it was just tried");
    assert!(plan.is_due(at(320_000), at(600_000)), "that try is five minutes ahead");
}

#[test]
fn a_queued_proactive_renewal_respects_the_backoff_of_an_on_demand_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingIssuer(AtomicUsize);
    impl crate::AccountGateway for CountingIssuer {
        fn open_authorize(&self, _: crate::Edition, _: &str, _: &str) -> Result<(), crate::GatewayError> {
            Err(crate::GatewayError::Unavailable)
        }
        fn exchange(&self, _: &crate::PkceExchange) -> Result<crate::SignInGrant, crate::GatewayError> {
            Err(crate::GatewayError::Unavailable)
        }
        fn refresh(
            &self,
            _: &codepuppy_contracts::primitives::Redacted<String>,
        ) -> Result<RenewalOutcome, crate::GatewayError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(crate::GatewayError::Unreachable)
        }
    }

    let h = due();
    let (epoch, held) = h.service.renewal_due().expect("proactive renewal queued while due");
    let issuer = CountingIssuer(AtomicUsize::new(0));

    // Before the queued Renewal lane worker runs, an on-demand 401 calls `renew` and fails (entering 30s backoff).
    assert_eq!(h.service.renew(&issuer, epoch, held), Err(crate::DomainError::RenewalFailed));
    assert_eq!(issuer.0.load(Ordering::SeqCst), 1);
    assert_eq!(h.service.renewal_due(), None, "within 30s failure backoff");

    // 1 second later (< 30s), the queued proactive job runs `renew_if_due`: it must NOT send a second request!
    h.clock.advance_millis(SECOND);
    assert_eq!(h.service.renew_if_due(&issuer, epoch, held), Ok(None));
    assert_eq!(issuer.0.load(Ordering::SeqCst), 1, "proactive renewal must honour the active failure backoff");
}
