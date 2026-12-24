//! What is said about what the toolkit answers. The system itself is asked by `native_system` of the
//! application, where a real bundle can be made.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

#[test]
fn a_locked_screen_and_another_user_both_mean_that_the_user_left() {
    for (event, change) in [
        (PowerEvent::WillSleep, PowerChange::WillSleep),
        (PowerEvent::DidWake { user: true }, PowerChange::Woke { for_user: true }),
        (PowerEvent::DidWake { user: false }, PowerChange::Woke { for_user: false }),
        (PowerEvent::ScreenLocked, PowerChange::UserLeft),
        (PowerEvent::SessionInactive, PowerChange::UserLeft),
        (PowerEvent::ScreenUnlocked, PowerChange::UserIsBack),
        (PowerEvent::SessionActive, PowerChange::UserIsBack),
    ] {
        assert_eq!(power_change(event), Some(change), "{event:?}");
    }
}

#[test]
fn a_login_item_says_what_the_user_can_do_about_it() {
    assert_eq!(login_item_state(LoginItemStatus::Enabled), Ok(LoginItemState::On));
    assert_eq!(login_item_state(LoginItemStatus::NotFound), Ok(LoginItemState::Off), "never turned on");
    assert_eq!(login_item_state(LoginItemStatus::RequiresApproval), Ok(LoginItemState::WaitsForApproval));
    assert_eq!(login_item_state(LoginItemStatus::Unsupported), Err(SystemFailure::Unsupported));
    assert_eq!(LoginItemError::Denied(String::new()).kind(), SystemFailure::NotPermitted);
    assert_eq!(LoginItemError::Failed(String::new()).kind(), SystemFailure::Unknown);
}
