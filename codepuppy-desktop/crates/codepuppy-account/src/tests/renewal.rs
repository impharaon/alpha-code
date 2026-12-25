//! When a renewal ahead of the end of the credentials is due.

use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};

use super::{Harness, at, harness, identity, issued};
use crate::renewal::RenewalPlan;
use crate::service::{RefreshFailure, RenewalAction, RenewalOutcome, RestoredAccount, StoredAuth};
use crate::{CredentialTable, PlatformPurposeScope, TokenPurpose};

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
    let purpose = TokenPurpose::platform(PlatformPurposeScope::AccountRead);
    let begun = h.service.begin_or_join_renewal(epoch, purpose, held).unwrap();
    let RenewalAction::Initiate { ticket_id, .. } = begun else { panic!("{begun:?}") };
    assert_eq!(h.service.renewal_due(), None, "one is on its way");
    h.service.settle_renewal(ticket_id, epoch, outcome).unwrap();
}

fn renewed_for(h: &Harness, lifetime: u32) -> RenewalOutcome {
    let ends_at = h.clock.now_utc().checked_add_millis(i64::from(lifetime)).unwrap();
    RenewalOutcome::Renewed { credentials: issued("next", ends_at, true), discovery: None }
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
    renews(&h, renewed_for(&h, 60 * MINUTE));
    assert_eq!(due_after(&h), 55 * MINUTE);
    renews(&h, renewed_for(&h, 6 * MINUTE));
    assert_eq!(due_after(&h), 4 * MINUTE);
    h.service.sign_out();
    h.clock.advance_millis(60 * MINUTE);
    assert_eq!(h.service.renewal_due(), None, "nobody is signed in any more");
}

#[test]
fn a_stored_sign_in_is_renewed_five_minutes_ahead_and_at_once_when_it_ended_meanwhile() {
    for (ends_at, waits) in [(12 * 60_000, 7 * MINUTE), (-60_000, 0)] {
        let h = harness();
        let auth = StoredAuth {
            epoch: h.service.current_epoch(),
            identity: identity("a"),
            edition: None,
            table: CredentialTable::from_issued(issued("a", at(ends_at), true)).unwrap(),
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
    renews(&h, renewed_for(&h, 10 * SECOND));
    assert_eq!(due_after(&h), 15 * MINUTE + 10 * SECOND, "used up before anybody could renew them");
    renews(&h, renewed_for(&h, 15 * MINUTE));
    assert_eq!(due_after(&h), 10 * MINUTE);
}

#[test]
fn another_sign_in_does_not_wait_for_what_the_one_before_was_answered() {
    let h = due();
    renews(&h, useless());
    // These end five minutes from now.
    h.sign_in("b", None);
    assert_eq!(due_after(&h), 200 * SECOND);
}

#[test]
fn a_clock_that_was_set_back_puts_no_renewal_off() {
    let mut plan = RenewalPlan::default();
    plan.asked(at(600_000));
    assert!(!plan.is_due(at(620_000), at(900_000)), "it was just tried");
    assert!(plan.is_due(at(320_000), at(600_000)), "that try is five minutes ahead");
}
