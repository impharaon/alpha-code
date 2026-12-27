//! The course of an update without a host, a lane or a server: what comes next, and what the windows may say.
#![allow(clippy::unwrap_used, clippy::panic)]

use super::super::tests::offered;
use super::*;
use crate::network::TransportFailure;

const WINDOW: WindowId = WindowId::new(3);
const AFTER: UpdateFailure = UpdateFailure::Unreachable(TransportFailure::Unreachable);

fn at(minutes: u64) -> MonotonicInstant {
    MonotonicInstant::from_nanos(minutes * 60 * 1_000_000_000)
}

fn ready(version: &str) -> UpdateState {
    UpdateState::Ready { version: version.to_owned() }
}

/// Puts `version` in place.
fn puts(version: &str) -> Option<UpdateStep> {
    Some(UpdateStep::PutInPlace { version: version.to_owned(), window: WINDOW })
}

/// A run that started at minute 0 with the release `left` from an earlier one.
fn started(left: Option<&str>) -> UpdateCourse {
    let mut course = UpdateCourse::new(true);
    assert_eq!(course.due(at(0)), Some(UpdateStep::LookWhatWasLeft));
    assert!(!course.begin(UpdateStep::LookWhatWasLeft, false, at(0)));
    assert_eq!((course.due(at(0)), course.ask()), (None, None), "one step at a time");
    course.found_left(false, left.map(str::to_owned), at(0));
    course
}

/// The check that is due at `minute`, or the user's, began, and found this.
fn checked(
    course: &mut UpdateCourse,
    is_asked: bool,
    minute: u64,
    found: Result<Found, UpdateFailure>,
) -> Option<UpdateStep> {
    course.begin(UpdateStep::Check, is_asked, at(minute));
    course.checked(found)
}

/// `version` was looked for, fetched and is ready.
fn with_ready(version: &'static str) -> UpdateCourse {
    let mut course = started(None);
    let fetch = Some(UpdateStep::Fetch(Box::new(offered(version))));
    assert_eq!(checked(&mut course, false, 0, Ok(Found::Newer(offered(version)))), fetch);
    assert_eq!(course.fetched(&offered(version), Ok(())), None);
    assert_eq!(*course.state(), ready(version));
    course
}

#[test]
fn a_check_is_due_every_ten_minutes_until_the_newest_release_is_ready() {
    let mut course = started(None);
    assert_eq!(checked(&mut course, false, 0, Ok(Found::Nothing)), None);
    assert_eq!(*course.state(), UpdateState::UpToDate);
    assert_eq!((course.due(at(9)), course.due(at(10))), (None, Some(UpdateStep::Check)));
    let mut course = with_ready("1.1.0");
    assert_eq!((course.due(at(60)), course.ask()), (None, None), "it is the answer");
    // What an earlier run left may not be the newest.
    course = started(Some("1.1.0"));
    assert_eq!((course.due(at(0)), course.ask()), (Some(UpdateStep::Check), Some(UpdateStep::Check)));
}

#[test]
fn a_copy_that_is_not_replaced_looks_for_nothing_from_then_on() {
    let mut course = started(None);
    let unsupported = UpdateFailure::System(SystemFailure::Unsupported);
    assert_eq!(checked(&mut course, false, 0, Err(unsupported)), None);
    for course in [course, UpdateCourse::new(false)] {
        assert_eq!((course.is_replaced(), course.due(at(60)), course.ask()), (false, None, None));
    }
}

#[test]
fn a_ready_release_stays_so_through_a_check_nobody_asked_for() {
    let mut course = started(Some("1.1.0"));
    assert!(!course.begin(UpdateStep::Check, false, at(0)), "the windows go on saying that it is ready");
    assert_eq!((course.state().clone(), course.checked(Err(AFTER))), (ready("1.1.0"), None));
    assert_eq!(*course.state(), ready("1.1.0"));
    // The user asked: it is said what came of it.
    assert!(course.begin(UpdateStep::Check, true, at(10)));
    assert_eq!(*course.state(), UpdateState::Checking);
    course.checked(Err(AFTER));
    assert_eq!(*course.state(), UpdateState::Failed);
}

#[test]
fn a_download_says_its_part_in_a_hundred_and_stops_without_a_word() {
    let mut course = started(None);
    checked(&mut course, false, 0, Ok(Found::Newer(offered("1.1.0"))));
    let at_percent = |percent| UpdateState::Downloading { version: String::from("1.1.0"), percent };
    assert_eq!(*course.state(), at_percent(0));
    assert!(course.has_fetched(500) && !course.has_fetched(501));
    assert_eq!(*course.state(), at_percent(50));
    assert!(course.has_fetched(9000), "more than there is");
    assert_eq!(*course.state(), at_percent(100));
    course.fetched(&offered("1.1.0"), Err(UpdateFailure::Stopped));
    assert_eq!(*course.state(), UpdateState::Idle);
}

#[test]
fn only_the_newest_release_is_put_in_place_and_at_once_when_it_is_known() {
    let mut course = with_ready("1.1.0");
    assert_eq!(course.install(WINDOW), puts("1.1.0"));
    // One an earlier run left is looked at once more, and the newer one is fetched and put in place without a further
    // word of the user.
    let mut course = started(Some("1.1.0"));
    assert_eq!(course.install(WINDOW), Some(UpdateStep::Check));
    let fetch = Some(UpdateStep::Fetch(Box::new(offered("1.2.0"))));
    assert_eq!(checked(&mut course, true, 0, Ok(Found::Newer(offered("1.2.0")))), fetch);
    assert_eq!(course.fetched(&offered("1.2.0"), Ok(())), puts("1.2.0"));
    assert_eq!(*course.state(), UpdateState::Installing { version: String::from("1.2.0") });
    // A check on its way goes on with it.
    let mut course = started(Some("1.1.0"));
    course.begin(UpdateStep::Check, false, at(0));
    assert_eq!(course.install(WINDOW), None);
    assert_eq!(course.checked(Ok(Found::Ready(offered("1.1.0")))), puts("1.1.0"));
    // What failed or was lost is not put in place later, when nobody waits for it any more.
    for ends in [|course: &mut UpdateCourse| drop(course.checked(Err(AFTER))), UpdateCourse::lost] {
        let mut course = started(Some("1.1.0"));
        course.begin(course.ask().unwrap(), true, at(0));
        course.want_newest(WINDOW);
        ends(&mut course);
        assert_eq!(checked(&mut course, false, 10, Ok(Found::Ready(offered("1.1.0")))), None);
        assert_eq!(*course.state(), ready("1.1.0"));
    }
}

#[test]
fn a_release_whose_files_are_gone_is_fetched_once_more_and_no_third_time() {
    let gone = |course: &mut UpdateCourse| {
        let step = course.install(WINDOW).or_else(|| course.want_newest(WINDOW)).unwrap();
        course.begin(step, true, at(1));
        course.handed_over("1.1.0".into(), HandedOver::Gone)
    };
    let mut course = with_ready("1.1.0");
    assert_eq!((gone(&mut course), course.state().clone()), (AfterHandOver::FetchAgain, UpdateState::Idle));
    assert_eq!(course.want_newest(WINDOW), Some(UpdateStep::Check));
    checked(&mut course, true, 1, Ok(Found::Newer(offered("1.1.0"))));
    assert_eq!(course.fetched(&offered("1.1.0"), Ok(())), puts("1.1.0"));
    let again = course.handed_over("1.1.0".into(), HandedOver::Gone);
    assert_eq!((again, course.state().clone()), (AfterHandOver::Nothing, UpdateState::Failed));

    let mut course = with_ready("1.1.0");
    let step = course.install(WINDOW).unwrap();
    course.begin(step, true, at(1));
    assert_eq!(course.handed_over("1.1.0".into(), HandedOver::Refused), AfterHandOver::TellRefused);
    assert_eq!(*course.state(), ready("1.1.0"), "the user may try again");
    assert_eq!(gone(&mut course), AfterHandOver::FetchAgain, "their next try has its own second one");
}

/// It is put in place as the application quits, which may take a while or be called off: nothing is looked for then.
#[test]
fn nothing_is_looked_for_after_a_release_was_handed_over() {
    let mut course = with_ready("1.1.0");
    let step = course.install(WINDOW).unwrap();
    course.begin(step, true, at(1));
    assert_eq!(course.handed_over("1.1.0".into(), HandedOver::Taken), AfterHandOver::Quit);
    assert_eq!((course.due(at(60)), course.ask(), course.install(WINDOW)), (None, None, None));
    assert_eq!(*course.state(), UpdateState::Installing { version: String::from("1.1.0") });
}

#[test]
fn what_an_earlier_run_failed_at_is_said_for_ten_minutes() {
    let mut course = UpdateCourse::new(true);
    course.begin(UpdateStep::LookWhatWasLeft, false, at(0));
    course.found_left(true, Some(String::from("1.1.0")), at(1));
    assert_eq!((course.state().clone(), course.due(at(10))), (UpdateState::Failed, None));
    assert_eq!(course.due(at(11)), Some(UpdateStep::Check));
}
