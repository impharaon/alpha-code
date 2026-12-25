//! Where the large parts of the application are, as `packages/ui-mac/src/main/runtimes-ipc.ts` says it.

use std::thread;
use std::time::{Duration, Instant};

use super::*;

#[path = "../support/runtimes.rs"]
mod played;
use played::{DOCUMENTS_BYTES, PlayedRuntimes, SPEECH_BYTES};

fn state(runtimes: &Runtimes, id: RuntimeId) -> RuntimeState {
    runtimes.statuses().into_iter().find(|status| status.id == id).unwrap().state
}

fn waits_for(what: &str, is_there: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !is_there() {
        assert!(Instant::now() < until, "{what}");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn the_page_says_of_each_what_is_there_and_how_large_it_is() {
    let port = PlayedRuntimes::new();
    let runtimes = Runtimes::new(Arc::new(port.clone()));
    assert_eq!(runtimes.statuses(), [], "nobody looked yet");
    assert!(!runtimes.fetch(RuntimeId::Speech));
    runtimes.look();
    let of = |id, state, version: &str, bytes| RuntimeStatus { id, state, version: version.to_owned(), bytes };
    let missing = [
        of(RuntimeId::Documents, RuntimeState::Missing, "26.8.3", DOCUMENTS_BYTES),
        of(RuntimeId::Speech, RuntimeState::Missing, "2024-07-17", SPEECH_BYTES),
    ];
    assert_eq!(runtimes.statuses(), missing);
    // The office program takes its archive and what was unpacked of it.
    port.finds(RuntimeId::Documents, OnDisk::Whole(1_100_000_000));
    port.finds(RuntimeId::Speech, OnDisk::Older("2023-01-01".to_owned()));
    assert_eq!(runtimes.statuses(), missing, "the disk is read when somebody looks, and never by a frame");
    runtimes.look();
    let now = [
        of(RuntimeId::Documents, RuntimeState::Ready, "26.8.3", 1_100_000_000),
        of(RuntimeId::Speech, RuntimeState::Outdated("2023-01-01".to_owned()), "2024-07-17", SPEECH_BYTES),
    ];
    assert_eq!(runtimes.statuses(), now);
    assert!(!runtimes.fetch(RuntimeId::Documents), "it is there");
    port.has_none(RuntimeId::Documents);
    runtimes.look();
    assert_eq!(runtimes.statuses()[0], of(RuntimeId::Documents, RuntimeState::Unsupported, "", 0));
    assert!(!runtimes.fetch(RuntimeId::Documents));
    assert_eq!(port.fetched(), []);
}

#[test]
fn a_fetch_is_on_its_way_until_it_ended_or_the_user_gave_it_up() {
    let port = PlayedRuntimes::new();
    let runtimes = Runtimes::new(Arc::new(port.clone()));
    let is = |id, wanted: RuntimeState| state(&runtimes, id) == wanted;
    runtimes.look();
    port.hold();
    assert!(runtimes.fetch(RuntimeId::Documents));
    assert!(matches!(state(&runtimes, RuntimeId::Documents), RuntimeState::Fetching(_)), "the press is seen at once");
    assert!(!runtimes.fetch(RuntimeId::Documents), "it is fetched once");
    let half = || is(RuntimeId::Documents, RuntimeState::Fetching(DOCUMENTS_BYTES / 2));
    waits_for("the half of it", half);
    assert_eq!(runtimes.statuses()[0].percent(), Some(49), "49.99999 is not 50 yet");
    // The other one is fetched beside it, and is not held up by it.
    assert!(!runtimes.stop(RuntimeId::Speech));
    assert!(runtimes.fetch(RuntimeId::Speech));
    waits_for("the other", || is(RuntimeId::Speech, RuntimeState::Fetching(SPEECH_BYTES / 2)));
    assert!(runtimes.stop(RuntimeId::Documents));
    waits_for("that is no failure", || is(RuntimeId::Documents, RuntimeState::Missing));
    port.go_on();
    waits_for("the end of the other", || is(RuntimeId::Speech, RuntimeState::Ready));
    assert_eq!(port.fetched(), [RuntimeId::Documents, RuntimeId::Speech]);

    // The end of the application ends what is on its way.
    port.hold();
    assert!(runtimes.fetch(RuntimeId::Documents));
    runtimes.stop_all();
    waits_for("the end", || is(RuntimeId::Documents, RuntimeState::Missing));
}

#[test]
fn a_fetch_nobody_goes_on_with_is_not_on_its_way() {
    /// Has nobody to fetch anything.
    struct Nobody;

    impl RuntimesPort for Nobody {
        fn look(&self, _: RuntimeId) -> Option<(Declared, OnDisk)> {
            Some((Declared { version: "1".to_owned(), bytes: 1 }, OnDisk::Nothing))
        }

        fn fetch(&self, _: RuntimeFetch) {}
    }

    let runtimes = Runtimes::new(Arc::new(Nobody));
    runtimes.look();
    assert!(runtimes.fetch(RuntimeId::Speech));
    assert_eq!(state(&runtimes, RuntimeId::Speech), RuntimeState::Missing);
}

#[test]
fn a_failed_fetch_keeps_its_reason_until_the_next_one() {
    let port = PlayedRuntimes::new();
    let runtimes = Runtimes::new(Arc::new(port.clone()));
    let is = |id, wanted: &RuntimeState| state(&runtimes, id) == *wanted;
    runtimes.look();
    port.ends(FetchEnd::Failed(RuntimeFailure::Refused(503)));
    let failed = RuntimeState::Failed(RuntimeFailure::Refused(503));
    assert!(runtimes.fetch(RuntimeId::Speech));
    waits_for("the reason", || is(RuntimeId::Speech, &failed));
    runtimes.look();
    assert_eq!(state(&runtimes, RuntimeId::Speech), failed, "a look does not take it away");
    port.ends(FetchEnd::There);
    port.hold();
    assert!(runtimes.fetch(RuntimeId::Speech));
    assert!(matches!(state(&runtimes, RuntimeId::Speech), RuntimeState::Fetching(_)));
    port.go_on();
    waits_for("it", || is(RuntimeId::Speech, &RuntimeState::Ready));

    // A chat that needed the program had it brought after a failure here.
    port.ends(FetchEnd::Failed(RuntimeFailure::Unreachable));
    assert!(runtimes.fetch(RuntimeId::Documents));
    waits_for("the failure", || is(RuntimeId::Documents, &RuntimeState::Failed(RuntimeFailure::Unreachable)));
    port.finds(RuntimeId::Documents, OnDisk::Whole(7));
    runtimes.look();
    assert_eq!(state(&runtimes, RuntimeId::Documents), RuntimeState::Ready);
}
