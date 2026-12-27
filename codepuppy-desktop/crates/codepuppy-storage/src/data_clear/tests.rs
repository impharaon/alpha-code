use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::ports::MonotonicInstant;

use super::*;
use crate::data_wipe::WipeReport;

const PRESSED_IN: WindowId = WindowId::new(1);
const LOST: &str = "the worker ended first";
const READ: &str = "a first run";

type State = DataClearState<(), &'static str, &'static str>;
type Ended = StepEnded<&'static str, &'static str>;
type Effect = ClearEffect<(), &'static str>;
type Failure = ClearFailure<&'static str>;

/// A clear and what the host around it does meanwhile, without a host.
struct Clearing {
    clear: State,
    around: Around,
}

impl Clearing {
    fn new() -> Self {
        let around = Around {
            host_unstopped: BTreeSet::new(),
            terminals: false,
            submitted: 0,
            now: MonotonicInstant::from_nanos(0),
            at: Instant::now(),
        };
        Self { clear: State::new(), around }
    }

    fn press(&mut self) -> ClearTicket {
        self.press_for(ClearLevel::Data)
    }

    fn press_for(&mut self, level: ClearLevel) -> ClearTicket {
        let now = (self.around.now, self.around.at);
        match self.clear.press(PRESSED_IN, level, (), now).unwrap() {
            ClearEffect::Quiesce(step) => step.ticket,
            _ => panic!("what runs is ended first"),
        }
    }

    fn settle(&mut self, ticket: ClearTicket, ended: Ended) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.clear.settle(ClearReceipt { ticket, ended }, &self.around, &mut effects);
        effects
    }

    fn begin_wipe(&mut self, ticket: ClearTicket) {
        let effects = self.settle(ticket, quiesced([]));
        assert!(
            matches!(&effects[..], [ClearEffect::Leave { again: false }, ClearEffect::Wipe(step)] if step.pause.is_zero())
        );
        self.queue_wipe(ticket);
    }

    fn queue_wipe(&mut self, ticket: ClearTicket) {
        self.around.submitted += 1;
        self.clear.wipe_queued(ticket, Some(self.around.submitted));
    }

    fn pass(&mut self, time: Duration) {
        self.around.at += time;
        self.around.now = MonotonicInstant::from_nanos(self.around.now.nanos() + time.as_nanos() as u64);
    }

    fn aborted(&self) -> Option<&ClearAbortReason> {
        match self.clear.phase() {
            ClearPhase::Aborted { reason, .. } => Some(reason),
            _ => None,
        }
    }

    fn take_told(&mut self, effects: &[Effect]) -> Option<Failure> {
        assert!(matches!(effects.last(), Some(ClearEffect::DeliverOutcome { asked_window: Some(PRESSED_IN) })));
        self.clear.take_unshown()
    }
}

fn quiesced(unstopped: impl IntoIterator<Item = ClearWriterKind>) -> Ended {
    StepEnded::Quiesced { unstopped: unstopped.into_iter().collect() }
}

/// A pass that left `left` behind.
fn passed(left: ClearLeftBehind) -> Ended {
    StepEnded::Passed { end: PassEnd::Removed(left), shown: Some(READ) }
}

fn all_gone() -> Ended {
    passed(ClearLeftBehind::default())
}

/// A pass that removed nothing, because this one still wrote.
fn kept(writer: ClearWriterKind) -> Ended {
    StepEnded::Passed { end: PassEnd::Kept(BTreeSet::from([writer])), shown: Some(READ) }
}

#[test]
fn a_save_on_its_way_is_waited_for_and_one_beside_the_wipe_is_wiped_too() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.around.host_unstopped = BTreeSet::from([ClearWriterKind::Storage]);
    for _ in 0..3 {
        let effects = clearing.settle(ticket, quiesced([]));
        assert!(matches!(&effects[..], [ClearEffect::Quiesce(step)] if step.pause == CLEAR_RECHECK));
    }
    clearing.around.host_unstopped.clear();
    clearing.begin_wipe(ticket);

    type Beside = fn(&mut Around);
    let beside: [Beside; 3] = [
        |around| {
            around.host_unstopped.insert(ClearWriterKind::Storage);
        },
        |around| around.submitted += 1,
        |around| around.terminals = true,
    ];
    for beside in beside {
        beside(&mut clearing.around);
        let effects = clearing.settle(ticket, all_gone());
        assert!(
            matches!(&effects[..], [ClearEffect::Leave { again: true }, ClearEffect::Wipe(step)] if step.pause == CLEAR_RECHECK)
        );
        assert!(matches!(clearing.clear.phase(), ClearPhase::Wiping { .. }));
        clearing.around.host_unstopped.clear();
        clearing.around.terminals = false;
        clearing.queue_wipe(ticket);
    }
    let effects = clearing.settle(ticket, all_gone());
    assert!(matches!(&effects[..], [ClearEffect::Show { shown: Some(_), .. }]));
    assert!(matches!(clearing.clear.phase(), ClearPhase::Completed { .. }));
}

#[test]
fn a_receipt_of_a_clear_that_is_over_does_nothing_to_the_next_one() {
    let mut clearing = Clearing::new();
    let earlier = clearing.press();
    clearing.settle(earlier, StepEnded::Lost(Some(LOST)));
    let next = clearing.press();
    assert_ne!(earlier, next);
    let phase = clearing.clear.phase().clone();
    for ended in [quiesced([]), all_gone(), StepEnded::Lost(Some(LOST))] {
        assert!(clearing.settle(earlier, ended).is_empty());
        clearing.clear.wipe_queued(earlier, Some(9));
        assert_eq!(clearing.clear.phase(), &phase);
    }
    clearing.begin_wipe(next);
    assert!(matches!(&clearing.settle(next, all_gone())[..], [ClearEffect::Show { .. }]));
    assert!(clearing.settle(next, all_gone()).is_empty());
    assert!(matches!(clearing.clear.phase(), ClearPhase::Completed { .. }));
}

#[test]
fn a_lost_step_ends_the_clear_and_wipes_only_with_a_leave() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    let effects = clearing.settle(ticket, StepEnded::Lost(Some(LOST)));
    assert_eq!(effects.len(), 1);
    assert_eq!(clearing.take_told(&effects), Some(ClearFailure::Other(LOST)));
    let stopped_at = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    assert_eq!(clearing.aborted(), Some(&stopped_at));

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    let effects = clearing.settle(ticket, StepEnded::Lost(Some(LOST)));
    let [ClearEffect::WipeHere(step)] = &effects[..] else { panic!("part of it may be gone already") };
    assert!(step.held.lock().unwrap().is_some(), "the leave is handed on");
    clearing.around.submitted += 1;
    let effects = clearing.settle(ticket, all_gone());
    let [ClearEffect::Leave { again: true }, ClearEffect::Show { shown: Some(_), .. }, _] = &effects[..] else {
        panic!("there is no other pass")
    };
    assert_eq!(clearing.take_told(&effects), Some(ClearFailure::Other(LOST)));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.settle(ticket, StepEnded::Lost(None));
    let effects = clearing.settle(ticket, StepEnded::Passed { end: PassEnd::ForeignRoot, shown: None });
    assert!(matches!(&effects[..], [ClearEffect::Return, ClearEffect::DeliverOutcome { .. }]));
    assert_eq!(clearing.take_told(&effects), Some(ClearFailure::ForeignRoot));
    clearing.press();
}

/// Carries the pass of `step` out as a thread would, where `other` answers what does not go as it should. Returns
/// what it reports.
fn carried_out<R>(mut step: WipeStep<R>, mut other: impl FnMut(PassStep) -> Option<PassFact>) -> Ended {
    let mut shown = None;
    while let Some(next) = step.pass.step() {
        shown = shown.or((next == PassStep::ReadAgain).then_some(READ));
        let went = match next {
            PassStep::EndSignIns | PassStep::LookForSignIns => PassFact::SignIns(1),
            PassStep::SignOutOfConnectors => PassFact::SignedOut(Some(true)),
            PassStep::StopWriters => PassFact::Writing(BTreeSet::new()),
            PassStep::RemoveFiles => PassFact::Removed(Ok(WipeReport::default())),
            _ => PassFact::Went(true),
        };
        step.pass.report(other(next).unwrap_or(went), step.pass.until());
    }
    StepEnded::Passed { end: step.pass.end(), shown }
}

/// The thread is lost before it signed the connectors out, and nobody does it in its place: they are named beside the
/// loss. So is whatever the files of the data root were not all gone for.
#[test]
fn what_a_clear_that_lost_its_thread_left_is_said_beside_the_loss() {
    let connectors = ClearLeftBehind { connectors: true, ..ClearLeftBehind::default() };
    let both = ClearLeftBehind { data: true, ..connectors };
    for (level, report, left) in [
        (ClearLevel::Credentials, WipeReport::default(), connectors),
        (ClearLevel::Data, WipeReport { removed: 1, data_stayed: true, connectors_stayed: true }, both),
    ] {
        let mut clearing = Clearing::new();
        let ticket = clearing.press_for(level);
        clearing.settle(ticket, quiesced([]));
        let mut effects = clearing.settle(ticket, StepEnded::Lost(Some(LOST)));
        let Some(ClearEffect::WipeHere(step)) = effects.pop() else { panic!("the clear goes on") };
        let removed = PassFact::Removed(Ok(report));
        let ended = carried_out(step, |step| (step == PassStep::RemoveFiles).then(|| removed.clone()));
        let effects = clearing.settle(ticket, ended);
        let told = ClearFailure::StayedAfter(Box::new(ClearFailure::Other(LOST)), left);
        assert_eq!(clearing.take_told(&effects), Some(told), "{level:?}");
        assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
    }
}

/// The application ends while the thread that removes is at it: nobody waits for that one, and nobody says how the
/// clear ended.
#[test]
fn a_loss_that_is_heard_of_while_the_thread_still_removes_holds_nobody_up() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    let effects = clearing.settle(ticket, quiesced([]));
    let [_, ClearEffect::Wipe(step)] = &effects[..] else { panic!("it is allowed to remove") };
    let removes = step.held.lock().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let effects = clearing.settle(ticket, StepEnded::Lost(Some(LOST)));
            tell.send((effects.len(), clearing.clear.phase().clone())).unwrap();
        });
        let heard = told.recv_timeout(Duration::from_secs(5));
        drop(removes);
        let (effects, phase) = heard.expect("it waited for the thread");
        assert!(effects == 0 && matches!(phase, ClearPhase::Wiping { .. }), "{phase:?}");
    });
}

/// The thread that empties the data root is lost after some steps, and something may still write as the clear goes on
/// without it.
#[test]
fn the_windows_go_back_to_what_they_held_unless_something_went_before_the_loss() {
    for (last, comes_back) in [(PassStep::CheckRoot, true), (PassStep::ForgetAccount, false)] {
        let mut clearing = Clearing::new();
        let ticket = clearing.press();
        let effects = clearing.settle(ticket, quiesced([]));
        let [ClearEffect::Leave { again: false }, ClearEffect::Wipe(step)] = &effects[..] else {
            panic!("the windows leave first")
        };
        let mut pass = step.pass.clone();
        while let Some(step) = pass.step() {
            let stops = step == PassStep::StopWriters;
            pass.report(if stops { PassFact::Writing(BTreeSet::new()) } else { PassFact::Went(true) }, pass.until());
            if step == last {
                break;
            }
        }
        let mut effects = clearing.settle(ticket, StepEnded::Lost(Some(LOST)));
        let Some(ClearEffect::WipeHere(step)) = effects.pop() else { panic!("the clear goes on") };
        let writing = PassFact::Writing(BTreeSet::from([ClearWriterKind::Storage]));
        let ended = carried_out(step, |step| (step == PassStep::StopWriters).then(|| writing.clone()));
        let effects = clearing.settle(ticket, ended);
        let returns = matches!(&effects[..], [ClearEffect::Return, ClearEffect::DeliverOutcome { .. }]);
        assert_eq!(returns, comes_back, "lost after {last:?}");
        if comes_back {
            assert_eq!(clearing.take_told(&effects), Some(ClearFailure::Other(LOST)));
        }
        clearing.press();
    }
}

#[test]
fn a_clear_gives_up_on_what_never_comes_to_rest() {
    use ClearWriterKind::{Engine, Storage, Terminal};

    let mut clearing = Clearing::new();
    for (step_writers, host_writers, stopped_at, expected_writers) in [
        (vec![Engine], vec![], ClearSubsystem::EngineSidecars, vec![Engine]),
        (vec![Terminal], vec![Storage], ClearSubsystem::EngineSidecars, vec![Terminal, Storage]),
        (vec![], vec![Storage], ClearSubsystem::PackageStore, vec![Storage]),
    ] {
        let ticket = clearing.press();
        clearing.around.host_unstopped = host_writers.into_iter().collect();
        clearing.pass(CLEAR_WITHIN);
        let effects = clearing.settle(ticket, quiesced(step_writers));
        assert_eq!(effects.len(), 1, "nothing is removed");
        assert_eq!(clearing.aborted(), Some(&ClearAbortReason::SubsystemFailedToQuiesce(stopped_at)));
        let told = clearing.take_told(&effects);
        assert_eq!(told, Some(ClearFailure::NotStopped(expected_writers.into_iter().collect())));
    }

    clearing.around.host_unstopped.clear();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.around.host_unstopped.insert(Storage);
    clearing.pass(CLEAR_WITHIN);
    let effects = clearing.settle(ticket, all_gone());
    assert!(matches!(&effects[..], [ClearEffect::Show { shown: Some(_), .. }, ClearEffect::DeliverOutcome { .. }]));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
}

#[test]
fn a_data_clear_names_what_stayed_without_hiding_one_part_behind_another() {
    let mut clearing = Clearing::new();
    for bits in 0..32_u8 {
        let is = |bit: u8| bits & (1 << bit) != 0;
        let left = ClearLeftBehind { data: is(0), credentials: is(1), connectors: is(2), wallet: is(3), wakes: is(4) };
        let ticket = clearing.press();
        clearing.begin_wipe(ticket);
        let effects = clearing.settle(ticket, passed(left));
        assert!(matches!(&effects[0], ClearEffect::Show { shown: Some(_), .. }));
        if left.is_empty() {
            assert_eq!((clearing.aborted(), effects.len()), (None, 1));
            continue;
        }
        let only_wakes = left == ClearLeftBehind { wakes: true, ..ClearLeftBehind::default() };
        let expected = if only_wakes { ClearAbortReason::WakesLeft } else { ClearAbortReason::WipeFailed };
        assert_eq!((clearing.aborted(), effects.len()), (Some(&expected), 2));
        assert_eq!(clearing.take_told(&effects), Some(ClearFailure::Stayed(left)));
    }
}

#[test]
fn a_clear_of_the_credentials_names_what_stays() {
    let mut clearing = Clearing::new();
    for bits in 0..8_u8 {
        let is = |bit: u8| bits & (1 << bit) != 0;
        let left =
            ClearLeftBehind { credentials: is(0), connectors: is(1), wallet: is(2), ..ClearLeftBehind::default() };
        let ticket = clearing.press_for(ClearLevel::Credentials);
        let effects = clearing.settle(ticket, quiesced([]));
        assert!(matches!(&effects[..], [ClearEffect::Wipe(_)]), "no window forgets anything it shows");
        let effects = clearing.settle(ticket, passed(left));
        assert!(matches!(&effects[0], ClearEffect::Show { shown: Some(_), .. }));
        if left.is_empty() {
            assert_eq!((clearing.aborted(), effects.len()), (None, 1));
        } else {
            assert_eq!((clearing.aborted(), effects.len()), (Some(&ClearAbortReason::WipeFailed), 2));
            assert_eq!(clearing.take_told(&effects), Some(ClearFailure::Stayed(left)));
        }
    }
}

#[test]
fn a_wipe_that_finds_something_running_removes_nothing_and_can_be_repeated() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    let effects = clearing.settle(ticket, kept(ClearWriterKind::Engine));
    assert!(matches!(&effects[..], [ClearEffect::Return, ClearEffect::DeliverOutcome { .. }]));
    let stopped_at = ClearAbortReason::SubsystemFailedToQuiesce(ClearSubsystem::EngineSidecars);
    assert_eq!(clearing.aborted(), Some(&stopped_at));
    let running = ClearFailure::NotStopped(BTreeSet::from([ClearWriterKind::Engine]));
    assert_eq!(clearing.take_told(&effects), Some(running));

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.around.submitted += 1;
    let effects = clearing.settle(ticket, all_gone());
    assert!(matches!(&effects[..], [ClearEffect::Leave { again: true }, ClearEffect::Wipe(_)]));
    let effects = clearing.settle(ticket, kept(ClearWriterKind::Storage));
    assert!(matches!(&effects[..], [ClearEffect::Show { shown: Some(_), .. }, ClearEffect::DeliverOutcome { .. }]));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
    let data = ClearLeftBehind { data: true, ..ClearLeftBehind::default() };
    assert_eq!(clearing.take_told(&effects), Some(ClearFailure::Stayed(data)));

    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    assert!(matches!(&clearing.settle(ticket, all_gone())[..], [ClearEffect::Show { .. }]));
    assert!(matches!(clearing.clear.phase(), ClearPhase::Completed { .. }));
}

/// When a second pass cannot begin, what the first one is known to have left is named beside the data.
#[test]
fn a_retry_wipe_that_cannot_begin_keeps_earlier_stayed_parts() {
    let mut clearing = Clearing::new();
    let ticket = clearing.press();
    clearing.begin_wipe(ticket);
    clearing.around.submitted += 1;
    let wakes = ClearLeftBehind { wakes: true, ..ClearLeftBehind::default() };
    let effects = clearing.settle(ticket, passed(wakes));
    assert!(matches!(&effects[..], [ClearEffect::Leave { again: true }, ClearEffect::Wipe(_)]));

    let effects = clearing.settle(ticket, kept(ClearWriterKind::Storage));
    let expected = ClearFailure::Stayed(ClearLeftBehind { data: true, ..wakes });
    assert_eq!(clearing.take_told(&effects), Some(expected), "earlier stayed wakes must not be lost");
}

/// A clear that is begun without a press ends like a pressed one: one pass, and what stays is named.
#[test]
fn a_clear_begun_directly_is_wiped_where_it_is_asked_for() {
    let mut clearing = Clearing::new();
    let (now, at) = (clearing.around.now, clearing.around.at);
    let until = at + Duration::from_millis(150);
    let generation = clearing.clear.begin_direct(ClearLevel::Data, now, 150, until).unwrap();
    let mut effects = Vec::new();
    let too_early = clearing.clear.wipe_direct(generation, Arc::default(), (now, at), &mut effects);
    assert_eq!((too_early, effects.len()), (Err(ClearError::WrongPhase), 0));
    for subsystem in ClearSubsystem::ALL {
        clearing.clear.report_direct(generation, subsystem, true, now).unwrap();
    }
    clearing.clear.wipe_direct(generation, Arc::default(), (now, at), &mut effects).unwrap();
    let [ClearEffect::Leave { again: false }, ClearEffect::WipeHere(step)] = &effects[..] else {
        panic!("the windows leave first")
    };
    assert_eq!((step.pass.until(), step.pass.level()), (until, ClearLevel::Data));
    let ticket = step.ticket;
    clearing.around.host_unstopped.insert(ClearWriterKind::Storage);
    let wallet = ClearLeftBehind { wallet: true, ..ClearLeftBehind::default() };
    let effects = clearing.settle(ticket, passed(wallet));
    assert!(matches!(
        &effects[..],
        [ClearEffect::Show { shown: Some(_), .. }, ClearEffect::DeliverOutcome { asked_window: None }]
    ));
    assert_eq!(clearing.clear.take_unshown(), Some(ClearFailure::Stayed(wallet)));
    assert_eq!(clearing.aborted(), Some(&ClearAbortReason::WipeFailed));
}

#[test]
fn a_clear_ends_the_writers_of_its_level_and_the_log_last() {
    let of = |level| ClearWriterKind::ended_by(level).collect::<Vec<_>>();
    assert_eq!(of(ClearLevel::Credentials), [ClearWriterKind::Engine, ClearWriterKind::Storage]);
    assert_eq!((of(ClearLevel::Data).len(), of(ClearLevel::Data).last()), (6, Some(&ClearWriterKind::Log)));
}

#[test]
fn a_clear_waits_at_the_gate_for_one_kind_of_writer_at_a_time() {
    let gate = ClearGate::new();
    let download = gate.enter(ClearWriterKind::Download).unwrap();
    gate.begin_scope(ClearLevel::Data);
    let now = Instant::now();
    assert!(gate.has_ended(ClearWriterKind::Shell, now) && !gate.has_ended(ClearWriterKind::Download, now));
    assert_eq!(gate.wait_for_scope(ClearLevel::Data, now), BTreeSet::from([ClearWriterKind::Download]));
    assert!(!download.is_current(), "what it still has to write is not written any more");
    drop(download);
    assert!(gate.has_ended(ClearWriterKind::Download, now));
}
