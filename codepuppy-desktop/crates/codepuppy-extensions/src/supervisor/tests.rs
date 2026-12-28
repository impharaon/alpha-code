//! Host-code supervision on a virtual clock: immediate import quarantine, planned stops never
//! counted, the rolling crash threshold with explicit re-enable, and the sleep/wake grace window.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};
use codepuppy_contracts::ports::ManualClock;

use super::*;

const T0: i64 = 1_700_000_000_000;

fn package(name: &str) -> PackageKey {
    PackageKey { id: PackageId::new(format!("opencode:{name}")).unwrap(), scope: InstallScope::Global }
}

fn attempt(name: &str) -> HostCodeAttemptId {
    HostCodeAttemptId::new(name).unwrap()
}

struct Rig {
    clock: ManualClock,
    supervisor: HostCodeSupervisor,
}

impl Rig {
    fn new() -> Self {
        Self {
            clock: ManualClock::starting_at(UtcTimestamp::from_epoch_millis(T0)),
            supervisor: HostCodeSupervisor::default(),
        }
    }

    fn now(&self) -> UtcTimestamp {
        self.clock.now_utc()
    }

    fn start(&mut self, generation: u64) -> EngineGeneration {
        let generation = EngineGeneration::new(generation);
        self.supervisor.engine_started(generation);
        generation
    }

    fn begin(&mut self, id: &str, pkg: &str, generation: EngineGeneration) -> Result<(), SupervisorError> {
        self.supervisor.begin_attempt(BeginAttempt {
            attempt_id: attempt(id),
            package: package(pkg),
            generation,
            started_at: self.now(),
        })
    }

    fn activate(&mut self, id: &str, pkg: &str, generation: EngineGeneration) {
        self.begin(id, pkg, generation).unwrap();
        self.supervisor.import_settled(&attempt(id), &self.clock).unwrap();
    }

    fn crash(&mut self, generation: EngineGeneration, id: Option<&str>, reason: TripReason) -> Vec<SupervisorEvent> {
        self.supervisor.report_crash(&CrashReport { generation, attempt: id.map(attempt), reason }, &self.clock)
    }

    fn phase(&self, id: &str) -> AttemptPhase {
        self.supervisor.attempt(&attempt(id)).unwrap().phase
    }

    fn advance(&self, millis: u32) {
        self.clock.advance_millis(millis);
    }
}

fn quarantined(events: &[SupervisorEvent]) -> Vec<(PackageKey, QuarantineState)> {
    events
        .iter()
        .filter_map(|event| match event {
            SupervisorEvent::PackageQuarantined { package, state } => Some((package.clone(), *state)),
            _ => None,
        })
        .collect()
}

#[test]
fn an_import_crash_quarantines_immediately_and_excludes_later_generations() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.begin("a1", "fragile", generation).unwrap();
    let events = rig.crash(generation, Some("a1"), TripReason::ImportCrash);
    assert_eq!(rig.phase("a1"), AttemptPhase::Failed { trip_reason: TripReason::ImportCrash });
    assert_eq!(
        quarantined(&events),
        vec![(
            package("fragile"),
            QuarantineState::Tripped { reason: TripReason::ImportCrash, tripped_at: rig.now(), attempts: 1 }
        )]
    );
    assert!(rig.supervisor.excluded_packages().contains(&package("fragile")));
    let next = rig.start(2);
    assert_eq!(rig.begin("a2", "fragile", next), Err(SupervisorError::Quarantined));
}

#[test]
fn any_crash_while_still_importing_is_attributed_with_certainty() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.begin("a1", "loading", generation).unwrap();
    rig.activate("b1", "settled", generation);
    let events = rig.crash(generation, None, TripReason::SidecarUnexpectedExit);
    assert_eq!(quarantined(&events).len(), 1, "only the importing package trips on one exit: {events:?}");
    assert!(matches!(
        rig.supervisor.quarantine_state(&package("loading")),
        QuarantineState::Tripped { reason: TripReason::SidecarUnexpectedExit, attempts: 1, .. }
    ));
    assert_eq!(rig.supervisor.quarantine_state(&package("settled")), QuarantineState::Clear);
    assert!(
        events.contains(&SupervisorEvent::GenerationFailed { generation, reason: TripReason::SidecarUnexpectedExit })
    );
}

#[test]
fn a_planned_stop_never_counts_as_a_crash() {
    let mut rig = Rig::new();
    for index in 1..=5u64 {
        let generation = rig.start(index);
        rig.activate(&format!("a{index}"), "steady", generation);
        rig.supervisor.planned_stop(generation);
        assert_eq!(rig.phase(&format!("a{index}")), AttemptPhase::PlannedStop);
        assert!(rig.crash(generation, None, TripReason::SidecarUnexpectedExit).is_empty(), "exit after a planned stop");
    }
    assert_eq!(rig.supervisor.quarantine_state(&package("steady")), QuarantineState::Clear);
    assert_eq!(rig.begin("again", "steady", EngineGeneration::new(1)), Err(SupervisorError::GenerationUnavailable));
}

#[test]
fn an_engine_that_is_to_end_begins_nothing_any_more() {
    let mut rig = Rig::new();
    // It had no code of a package so far, so nothing is known of it.
    let generation = EngineGeneration::new(3);
    rig.supervisor.planned_stop(generation);
    assert_eq!(rig.begin("late", "steady", generation), Err(SupervisorError::GenerationUnavailable));
}

#[test]
fn what_the_last_run_left_under_way_is_held_back_at_once() {
    let mut rig = Rig::new();
    let left = [("a1", "importing"), ("a2", "importing"), ("b1", "settled")].map(|(id, pkg)| BeginAttempt {
        attempt_id: attempt(id),
        package: package(pkg),
        generation: EngineGeneration::new(1),
        started_at: rig.now(),
    });
    rig.advance(3_600_000);
    let events = rig.supervisor.left_under_way(left, rig.now());
    let state = QuarantineState::Tripped { reason: TripReason::IncompleteStart, tripped_at: rig.now(), attempts: 1 };
    assert_eq!(quarantined(&events), ["importing", "settled"].map(|pkg| (package(pkg), state)));
    for id in ["a1", "a2", "b1"] {
        assert_eq!(rig.phase(id), AttemptPhase::Failed { trip_reason: TripReason::IncompleteStart });
    }
    // The first engine of this run may have the number theirs had, and is another one all the same.
    let first = rig.start(1);
    rig.activate("c1", "steady", first);
    assert_eq!(rig.begin("a3", "importing", first), Err(SupervisorError::Quarantined));
    rig.supervisor.reenable(&package("importing")).unwrap();
    rig.activate("a4", "importing", first);
}

#[test]
fn repeated_crashes_inside_the_window_trip_and_only_the_user_can_reset() {
    let mut rig = Rig::new();
    let first = rig.start(1);
    rig.activate("a1", "flaky", first);
    let events = rig.crash(first, Some("a1"), TripReason::UncaughtException);
    assert!(quarantined(&events).is_empty(), "one crash stays below the threshold");
    assert_eq!(rig.phase("a1"), AttemptPhase::Failed { trip_reason: TripReason::UncaughtException });

    rig.advance(60_000);
    let second = rig.start(2);
    rig.activate("a2", "flaky", second);
    let events = rig.crash(second, None, TripReason::SidecarUnexpectedExit);
    assert_eq!(
        quarantined(&events),
        vec![(
            package("flaky"),
            QuarantineState::Tripped { reason: TripReason::RepeatedCrashThreshold, tripped_at: rig.now(), attempts: 2 }
        )]
    );
    let third = rig.start(3);
    assert_eq!(rig.begin("a3", "flaky", third), Err(SupervisorError::Quarantined));

    rig.supervisor.reenable(&package("flaky")).unwrap();
    assert_eq!(rig.supervisor.quarantine_state(&package("flaky")), QuarantineState::Clear);
    assert_eq!(rig.supervisor.reenable(&package("flaky")), Err(SupervisorError::NotQuarantined));
    // History was cleared with the quarantine: one new crash does not trip again.
    let fourth = rig.start(4);
    rig.activate("a4", "flaky", fourth);
    assert!(quarantined(&rig.crash(fourth, Some("a4"), TripReason::UncaughtException)).is_empty());
}

#[test]
fn crashes_outside_the_rolling_window_are_forgotten() {
    let mut rig = Rig::new();
    let first = rig.start(1);
    rig.activate("a1", "rare", first);
    rig.crash(first, Some("a1"), TripReason::UncaughtException);
    rig.advance(600_001);
    let second = rig.start(2);
    rig.activate("a2", "rare", second);
    assert!(quarantined(&rig.crash(second, Some("a2"), TripReason::UncaughtException)).is_empty());
}

#[test]
fn an_upgrade_clears_the_old_versions_quarantine() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.begin("a1", "fixed", generation).unwrap();
    rig.crash(generation, Some("a1"), TripReason::ImportCrash);
    rig.supervisor.package_upgraded(&package("fixed"));
    let next = rig.start(2);
    rig.begin("a2", "fixed", next).unwrap();
}

/// The ledger may be busy when a package breaks its engine. What it does not take then it is told again, unless the
/// package is held back no more.
#[test]
fn a_trip_waits_for_the_ledger_until_it_is_recorded_or_counts_no_more() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    for (id, pkg) in [("a1", "one"), ("a2", "one"), ("b1", "two"), ("c1", "three"), ("d1", "four")] {
        rig.begin(id, pkg, generation).unwrap();
    }
    rig.crash(generation, None, TripReason::SidecarUnexpectedExit);
    let (reason, at) = (TripReason::SidecarUnexpectedExit, rig.now());
    let trip = |pkg: &str, ids: &[&str]| Trip {
        package: package(pkg),
        reason,
        at,
        attempts: ids.iter().copied().map(attempt).collect(),
    };
    let supervisor = &mut rig.supervisor;
    let told = |supervisor: &mut HostCodeSupervisor, refused: &str| {
        let mut told = Vec::new();
        let has_taken = supervisor.record(|what| {
            let Unrecorded::Trip(trip) = what else { return true };
            told.push(trip.clone());
            trip.package != package(refused)
        });
        (told, has_taken, supervisor.is_recorded())
    };
    assert_eq!(told(supervisor, "two"), (vec![trip("one", &["a1", "a2"]), trip("two", &["b1"])], true, false));
    // Another version of the one is there by now, and the user lets the next one back in.
    supervisor.package_upgraded(&package("two"));
    supervisor.reenable(&package("three")).unwrap();
    assert_eq!(told(supervisor, "four"), (vec![trip("four", &["d1"])], false, false));
    assert_eq!(told(supervisor, "nobody"), (vec![trip("four", &["d1"])], true, true));
    assert_eq!(told(supervisor, "nobody"), (Vec::new(), false, true));
}

/// Of an attempt that is on record as failed the next run of the host makes nothing any more, so what it led to is
/// recorded first. What the ledger refuses is told again, and so is all after it.
#[test]
fn how_an_attempt_went_is_told_after_what_it_led_to_and_until_it_is_recorded() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.begin("a1", "broken", generation).unwrap();
    rig.activate("b1", "steady", generation);
    rig.crash(generation, Some("a1"), TripReason::ImportCrash);
    let mut told = |taken: usize| {
        let mut told = Vec::new();
        rig.supervisor.record(|what| {
            told.push(match what {
                Unrecorded::Trip(_) => String::from("trip"),
                Unrecorded::Attempt(id, phase) => format!("{} {phase:?}", id.as_str()),
            });
            told.len() <= taken
        });
        (told.join(", "), rig.supervisor.is_recorded())
    };
    let failed = "a1 Failed { trip_reason: ImportCrash }";
    assert_eq!(told(0), (String::from("trip"), false));
    assert_eq!(told(1), (format!("trip, {failed}"), false));
    assert_eq!(told(1), (format!("{failed}, b1 Active"), false));
    assert_eq!(told(9), (String::from("b1 Active"), true));
    assert_eq!(told(9), (String::new(), true));
}

/// It is on record as importing before it is begun, and stays so until this is told otherwise: the next run of the host
/// would hold its package back.
#[test]
fn an_attempt_that_is_refused_ended_as_planned() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.begin("a1", "broken", generation).unwrap();
    rig.crash(generation, Some("a1"), TripReason::ImportCrash);
    rig.supervisor.record(|_| true);
    assert_eq!(rig.begin("a2", "broken", generation), Err(SupervisorError::Quarantined));
    rig.supervisor.planned_stop(generation);
    assert_eq!(rig.begin("b1", "steady", generation), Err(SupervisorError::GenerationUnavailable));
    let mut told = Vec::new();
    rig.supervisor.record(|what| {
        let Unrecorded::Attempt(id, phase) = what else { panic!("nothing broke since") };
        told.push((id.clone(), phase));
        true
    });
    assert_eq!(told, ["a2", "b1"].map(|id| (attempt(id), AttemptPhase::PlannedStop)));
}

/// Its code is in the engine that has it until that ends. What was imported of it is not to stay there, and what does
/// not come back still holds that engine up.
#[test]
fn what_the_code_of_a_removed_package_does_is_held_against_nothing_that_comes_after_it() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    for id in ["settles", "hangs"] {
        rig.begin(id, "gone", generation).unwrap();
    }
    rig.supervisor.package_removed(&package("gone"));
    let settled = rig.supervisor.import_settled(&attempt("settles"), &rig.clock);
    assert_eq!((settled, rig.phase("settles")), (Err(SupervisorError::InvalidTransition), AttemptPhase::PlannedStop));
    rig.advance(60_000);
    let events = rig.supervisor.tick(&rig.clock);
    assert!(events.contains(&SupervisorEvent::GenerationFailed { generation, reason: TripReason::HandshakeTimeout }));
    assert_eq!(quarantined(&events), []);
    let next = rig.start(2);
    rig.activate("again", "gone", next);
}

#[test]
fn a_stalled_import_trips_and_stops_its_generation_without_blaming_bystanders() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.activate("ok", "bystander", generation);
    rig.begin("hang", "hanger", generation).unwrap();
    rig.advance(59_999);
    assert!(rig.supervisor.tick(&rig.clock).is_empty());
    rig.advance(1);
    let events = rig.supervisor.tick(&rig.clock);
    assert!(matches!(
        rig.supervisor.quarantine_state(&package("hanger")),
        QuarantineState::Tripped { reason: TripReason::HandshakeTimeout, .. }
    ));
    assert!(events.contains(&SupervisorEvent::GenerationFailed { generation, reason: TripReason::HandshakeTimeout }));
    assert_eq!(rig.phase("ok"), AttemptPhase::PlannedStop, "collateral stop is a planned stop");
    assert_eq!(rig.supervisor.quarantine_state(&package("bystander")), QuarantineState::Clear);
}

/// When an engine counts as silent is decided where it is looked after (`codepuppy_engine::life`).
#[test]
fn an_engine_that_fell_silent_counts_once_per_package_in_it() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.activate("a1", "quiet", generation);
    let reason = TripReason::HeartbeatStall;
    let failed = SupervisorEvent::AttemptFailed { attempt: attempt("a1"), package: package("quiet"), reason };
    let events = rig.crash(generation, None, reason);
    let expected = [failed, SupervisorEvent::GenerationFailed { generation, reason }];
    assert_eq!(events, expected, "one stall is below the crash threshold");
    assert_eq!(rig.phase("a1"), AttemptPhase::Failed { trip_reason: reason });
    assert_eq!(rig.crash(generation, None, TripReason::SidecarUnexpectedExit), [], "it is judged once");
}

#[test]
fn sleep_and_wake_never_trip_a_false_handshake_timeout() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.activate("live", "awake", generation);
    rig.begin("loading", "importer", generation).unwrap();
    rig.advance(10_000);

    rig.supervisor.notify_system_sleep();
    rig.advance(3_600_000); // the lid stayed closed for an hour
    assert!(rig.supervisor.tick(&rig.clock).is_empty(), "nothing is judged while asleep");
    rig.supervisor.notify_system_wake(&rig.clock);
    assert!(rig.supervisor.tick(&rig.clock).is_empty(), "nothing is judged on wake");
    rig.advance(29_999);
    assert!(rig.supervisor.tick(&rig.clock).is_empty(), "still inside the grace window");
    rig.advance(29_000);
    assert!(rig.supervisor.tick(&rig.clock).is_empty(), "an import has the whole of its time again");
    assert_eq!(rig.phase("live"), AttemptPhase::Active);
    assert_eq!(rig.phase("loading"), AttemptPhase::Importing);

    // One that truly stalls is still caught later.
    rig.advance(2_000);
    let events = rig.supervisor.tick(&rig.clock);
    assert!(events.contains(&SupervisorEvent::GenerationFailed { generation, reason: TripReason::HandshakeTimeout }));
    assert_eq!(rig.supervisor.quarantine_state(&package("awake")), QuarantineState::Clear);
}

#[test]
fn without_the_grace_window_the_same_sleep_would_have_tripped() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.begin("loading", "importer", generation).unwrap();
    rig.advance(3_600_000);
    let events = rig.supervisor.tick(&rig.clock);
    assert!(events.contains(&SupervisorEvent::GenerationFailed { generation, reason: TripReason::HandshakeTimeout }));
}

impl Rig {
    /// The host looks `after` some time and finds that engine `running`.
    fn look(&mut self, after: u32, running: Option<EngineGeneration>) -> Vec<SupervisorEvent> {
        self.advance(after);
        self.supervisor.look(running, &self.clock)
    }
}

#[test]
fn code_that_hangs_while_it_is_loaded_is_held_back_as_soon_as_its_engine_counts_as_silent() {
    for bystander in [None, Some("bystander")] {
        let mut rig = Rig::new();
        let generation = EngineGeneration::new(1);
        if let Some(bystander) = bystander {
            rig.activate("ok", bystander, generation);
        }
        rig.begin("hang", "hanger", generation).unwrap();
        rig.crash(generation, None, TripReason::HeartbeatStall);
        let held = rig.supervisor.quarantine_state(&package("hanger"));
        assert!(matches!(held, QuarantineState::Tripped { reason: TripReason::HeartbeatStall, .. }), "{held:?}");
        assert_eq!(rig.supervisor.excluded_packages().len(), 1, "nobody else is");
    }
}

#[test]
fn an_engine_that_does_not_run_any_more_is_not_held_to_anything() {
    let mut rig = Rig::new();
    let generation = EngineGeneration::new(1);
    rig.activate("a1", "good", generation);
    rig.begin("a2", "slow", generation).unwrap();
    rig.look(5_000, Some(generation));
    for _ in 0..20 {
        assert_eq!(rig.look(5_000, None), []);
    }
}

/// As after a sleep of the computer that nobody told of.
#[test]
fn the_time_in_which_nobody_looked_does_not_count() {
    let mut rig = Rig::new();
    let generation = EngineGeneration::new(1);
    rig.begin("a1", "slow", generation).unwrap();
    rig.look(5_000, Some(generation));
    assert_eq!(rig.look(3_600_000, Some(generation)), []);
    for _ in 0..11 {
        assert_eq!(rig.look(5_000, Some(generation)), [], "it has the whole of its time again");
    }
    let failed = SupervisorEvent::GenerationFailed { generation, reason: TripReason::HandshakeTimeout };
    assert!(rig.look(5_000, Some(generation)).contains(&failed), "and is held to it from then on");
}

/// Whoever looks after the engine waits less long for one with such code in it.
#[test]
fn an_engine_has_code_in_it_from_its_load_to_its_end() {
    let mut rig = Rig::new();
    let (one, two) = (rig.start(1), rig.start(2));
    let runs = |rig: &Rig| [one, two].map(|generation| rig.supervisor.runs_code(generation));
    assert_eq!(runs(&rig), [false, false]);
    rig.begin("a1", "good", one).unwrap();
    assert_eq!(runs(&rig), [true, false]);
    rig.supervisor.import_settled(&attempt("a1"), &rig.clock).unwrap();
    assert_eq!(runs(&rig), [true, false]);
    rig.supervisor.planned_stop(one);
    assert_eq!(runs(&rig), [false, false]);
}

#[test]
fn active_attempts_become_healthy_after_the_healthy_period() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.activate("a1", "good", generation);
    for _ in 0..5 {
        rig.advance(12_000);
        let events = rig.supervisor.tick(&rig.clock);
        if rig.phase("a1") == AttemptPhase::Healthy {
            assert_eq!(events, vec![SupervisorEvent::AttemptHealthy { attempt: attempt("a1") }]);
        }
    }
    assert_eq!(rig.phase("a1"), AttemptPhase::Healthy);
    // A post-healthy engine exit still counts toward the window.
    rig.crash(generation, None, TripReason::SidecarUnexpectedExit);
    assert_eq!(rig.phase("a1"), AttemptPhase::Failed { trip_reason: TripReason::SidecarUnexpectedExit });
}

#[test]
fn transitions_are_checked() {
    let mut rig = Rig::new();
    let generation = rig.start(1);
    rig.begin("a1", "p", generation).unwrap();
    assert_eq!(rig.begin("a1", "p", generation), Err(SupervisorError::DuplicateAttempt));
    rig.supervisor.import_settled(&attempt("a1"), &rig.clock).unwrap();
    assert_eq!(rig.supervisor.import_settled(&attempt("a1"), &rig.clock), Err(SupervisorError::InvalidTransition));
    assert_eq!(rig.supervisor.import_settled(&attempt("zz"), &rig.clock), Err(SupervisorError::UnknownAttempt));
    let restored = HostCodeSupervisor::default().with_quarantines([(
        package("p"),
        QuarantineState::Tripped { reason: TripReason::HeartbeatStall, tripped_at: rig.now(), attempts: 2 },
    )]);
    assert!(restored.excluded_packages().contains(&package("p")));
}

/// The same package for everybody and for one project is two of them. Each breaks, is let back in and is replaced by
/// itself.
#[test]
fn a_package_that_is_installed_for_two_is_held_back_only_where_it_broke() {
    let mut rig = Rig::new();
    let everywhere = package("notes");
    let project = InstallScope::Project { project_id: ProjectId::new("a").unwrap() };
    let here = PackageKey { scope: project, ..everywhere.clone() };
    let breaks = |rig: &mut Rig, generation: u64, package: &PackageKey| {
        let generation = rig.start(generation);
        let id = format!("load-{}", generation.get());
        let (attempt_id, started_at) = (attempt(&id), rig.now());
        let begun = BeginAttempt { attempt_id, package: package.clone(), generation, started_at };
        rig.supervisor.begin_attempt(begun).unwrap();
        rig.crash(generation, Some(&id), TripReason::ImportCrash)
    };
    let held = |rig: &Rig| [&everywhere, &here].map(|it| rig.supervisor.quarantine_state(it) != QuarantineState::Clear);

    let events = breaks(&mut rig, 1, &everywhere);
    let broken: Vec<PackageKey> = quarantined(&events).into_iter().map(|(package, _)| package).collect();
    assert_eq!(broken, std::slice::from_ref(&everywhere));
    assert_eq!(held(&rig), [true, false]);
    // What replaces the other lets this one off nothing, and it cannot be let back in where it did not break.
    rig.supervisor.package_upgraded(&here);
    assert_eq!(rig.supervisor.reenable(&here), Err(SupervisorError::NotQuarantined));
    assert_eq!(held(&rig), [true, false]);
    breaks(&mut rig, 2, &here);
    assert_eq!(held(&rig), [true, true]);
    rig.supervisor.reenable(&everywhere).unwrap();
    assert_eq!(held(&rig), [false, true]);
}

/// The engine that runs has the old version in it until the next one starts, which may be a turn later.
#[test]
fn what_a_version_does_that_was_replaced_is_not_held_against_the_new_one() {
    let mut rig = Rig::new();
    let old = rig.start(1);
    rig.begin("old", "notes", old).unwrap();
    rig.supervisor.package_upgraded(&package("notes"));
    assert!(rig.supervisor.runs_code(old), "it is in there still");
    let events = rig.crash(old, None, TripReason::SidecarUnexpectedExit);
    let failed = |id: &str| SupervisorEvent::AttemptFailed {
        attempt: attempt(id),
        package: package("notes"),
        reason: TripReason::SidecarUnexpectedExit,
    };
    assert!(events.contains(&failed("old")), "{events:?}");
    assert_eq!(
        (quarantined(&events), rig.supervisor.quarantine_state(&package("notes"))),
        (vec![], QuarantineState::Clear)
    );

    // The new one is judged by what it does itself, from the start.
    for (id, generation) in [("new", 2), ("again", 3)] {
        let generation = rig.start(generation);
        rig.activate(id, "notes", generation);
        let events = rig.crash(generation, None, TripReason::SidecarUnexpectedExit);
        assert!(events.contains(&failed(id)), "{events:?}");
        assert_eq!(quarantined(&events).len(), usize::from(id == "again"), "{id}");
    }
}
