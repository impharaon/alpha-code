//! For whom a task that is back is, whether it was to end, and which engine has it.

use std::cell::{Cell, RefCell};

use codepuppy_contracts::entities::{AutomationRunId, CanonicalDirectory, EngineGeneration, SessionId};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use serde_json::{Value, json};

use super::{Harness, account, epoch, job};
use crate::delivery::Attempt;
use crate::jobs::{CloudAnswer, CloudJobService};
use crate::limits::CheckedLimits;
use crate::tasks::TaskOrder;
use crate::tools::{CloudRequestPlanner, CloudToolCall, FirstPartyCloudTool, UploadConsentLedger};
use crate::{BackDue, Errand, RunReturn, TakingEngine, TaskFollower};

/// The tasks of one chat, and the engine that is there to take them.
struct World {
    h: Harness,
    jobs: CloudJobService,
    engine: Cell<u64>,
    /// How often it opened the project of the chat.
    openings: Cell<u32>,
    /// Whether it was told that nobody attends the chat.
    is_unattended: Cell<bool>,
    /// What the automations say of a run, as far as they can be read.
    goes_on: Cell<Option<bool>>,
}

impl World {
    fn new() -> Self {
        let h = Harness::new(1);
        let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
        let (engine, openings) = (Cell::new(1), Cell::new(1));
        Self { h, jobs, engine, openings, is_unattended: Cell::new(false), goes_on: Cell::new(None) }
    }

    fn now(&self) -> MonotonicInstant {
        self.h.clock.monotonic()
    }

    /// The task `id` is ordered in the chat, by `run` where one works in it.
    fn begins(&self, id: &str, run: Option<&str>) {
        self.h.transport.answer(Ok(CloudAnswer::Accepted { job: job(id) }));
        let order = TaskOrder {
            kind: None,
            folder: CanonicalDirectory::new("/work/notes").unwrap(),
            session: Some(SessionId::new("ses_1").unwrap()),
            run: run.map(|run| AutomationRunId::new(run).unwrap()),
        };
        let body = json!({ "kind": id }).to_string().into_bytes();
        let call = CloudToolCall { order: Some(order), ..CloudToolCall::new(FirstPartyCloudTool::Dispatch, body) };
        let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
        self.jobs.dispatch(&call, &CloudRequestPlanner::new(&limits, &consents), &self.h.ctx()).unwrap();
    }

    fn ends(&self, id: &str, phase: &str) {
        let said = json!({
            "schema_version": 1, "job_id": id, "status": phase, "result": Value::Null, "error": null,
        });
        self.jobs.record_status(said.to_string().as_bytes(), &self.h.ctx()).unwrap();
    }

    fn is_saved(&self, id: &str) {
        let (now, account, storage) = (self.now(), self.h.account.as_ref(), self.h.storage.as_ref());
        self.jobs.attempted(&job(id), epoch(1), Attempt::Saved, now, account, storage).unwrap();
    }

    fn comes_back(&self, id: &str, run: Option<&str>) {
        self.begins(id, run);
        self.ends(id, "completed");
        self.is_saved(id);
    }

    /// The user presses its stop. It is written after that.
    fn is_to_end(&self, id: &str) {
        self.jobs.want_stop(&job(id), &account(1)).unwrap();
    }

    fn is_written(&self) {
        self.jobs.flush(self.h.storage.as_ref()).unwrap();
    }

    /// The application starts again, with what is on record, and another engine.
    fn restarts(&mut self) {
        self.jobs = CloudJobService::load(self.h.storage.as_ref()).unwrap();
        self.engine.set(self.engine.get() + 1);
    }

    /// What `ask` makes of the engine and the automations of the moment.
    fn asks<T>(&self, ask: impl FnOnce(&TakingEngine<'_>, &dyn Fn(&AutomationRunId) -> Option<bool>) -> T) -> T {
        let generation = EngineGeneration::new(self.engine.get());
        let (openings, is_unattended) = (|_: &_| self.openings.get(), |_: &_| self.is_unattended.get());
        let engine = TakingEngine { generation, openings: &openings, is_unattended: &is_unattended };
        ask(&engine, &|_| self.goes_on.get())
    }

    fn due(&self) -> Option<BackDue> {
        self.asks(|engine, goes_on| self.jobs.back_due(&account(1), engine, goes_on, self.now()))
    }

    /// One round: what the engine is given in it.
    fn given(&self) -> Vec<String> {
        let given = RefCell::new(Vec::new());
        let give = |back: &RunReturn| {
            given.borrow_mut().push(back.job.as_str().to_owned());
            true
        };
        self.due().iter().for_each(|due| self.jobs.give_back(due, give, self.now(), self.h.storage.as_ref()));
        given.into_inner()
    }

    /// The engine `by` says whether it took the task `id`.
    fn says(&self, id: &str, by: u64, is_taken: bool) {
        let by = EngineGeneration::new(by);
        self.jobs.back_answered(&job(id), by, is_taken, self.now(), self.h.storage.as_ref());
    }

    /// The tasks somebody is still to go on with.
    fn waits(&self) -> Vec<String> {
        self.jobs.returns(&account(1)).iter().map(|back| back.job.as_str().to_owned()).collect()
    }
}

const NONE: [&str; 0] = [];

/// What it made is fetched all the same, whenever the user wanted it to end and whichever of the two was quicker, also
/// over a restart and before that wish is written. Nobody goes on with that, and nobody waits for it. One that failed by
/// itself is told of.
#[test]
fn a_task_the_user_wanted_to_end_is_saved_and_comes_back_to_nobody() {
    let wishes = ["while it runs", "while its files are fetched", "once it is back"];
    let ends = [(None, "cancelled"), (None, "completed"), (Some("run_1"), "completed")];
    let ends = ends.into_iter().flat_map(|end| [(end, true), (end, false)]);
    for (moment, when) in wishes.into_iter().enumerate() {
        for ((run, phase), is_written) in ends.clone() {
            let mut world = World::new();
            world.goes_on.set(Some(true));
            world.is_unattended.set(true);
            world.begins("job_1", run);
            for step in 0..wishes.len() {
                if step == moment {
                    world.is_to_end("job_1");
                    if is_written {
                        world.is_written();
                        world.restarts();
                    }
                }
                match step {
                    0 => world.ends("job_1", phase),
                    1 => {
                        assert_eq!(world.jobs.due(&account(1), world.now()).len(), 1, "{when}: it is fetched");
                        world.is_saved("job_1");
                    }
                    _ => {}
                }
            }
            assert_eq!((world.waits().len(), world.jobs.not_back()), (0, Vec::new()), "{when}");
            assert_eq!(world.given(), NONE, "{when}");
        }
    }

    let world = World::new();
    world.begins("job_1", None);
    world.ends("job_1", "failed");
    world.is_saved("job_1");
    assert_eq!(world.given(), ["job_1"]);
}

/// As long as the automations cannot be read nobody knows whether the user stopped the run a task is for. It waits, also
/// over a restart, and leaves without a word once it shows that nobody goes on with it. What the user ordered in the
/// same chat does not wait for that.
#[test]
fn a_task_of_a_run_waits_until_somebody_knows_what_that_run_is_to_do() {
    let mut world = World::new();
    world.comes_back("job_of_the_run", Some("run_1"));
    world.comes_back("job_of_the_user", None);
    world.is_unattended.set(true);
    assert_eq!(world.given(), ["job_of_the_user"]);
    world.says("job_of_the_user", 1, true);
    for _ in 0..2 {
        assert_eq!(world.given(), NONE);
        assert_eq!(world.waits(), ["job_of_the_run"]);
        world.restarts();
    }
    world.goes_on.set(Some(false));
    assert_eq!(world.given(), NONE);
    for _ in 0..2 {
        assert_eq!(world.waits(), NONE);
        world.restarts();
    }
}

/// An engine that does not know yet that nobody attends the chat would ask somebody, so it gets the task of a run only
/// after that. Once the run is over the user goes on in its chat, and what they order there is theirs.
#[test]
fn a_chat_a_run_worked_in_goes_on_with_what_the_user_orders_in_it() {
    let world = World::new();
    world.goes_on.set(Some(true));
    world.comes_back("job_of_the_run", Some("run_1"));
    assert_eq!(world.given(), NONE);
    world.is_unattended.set(true);
    assert_eq!(world.given(), ["job_of_the_run"]);
    world.says("job_of_the_run", 1, true);

    world.goes_on.set(Some(false));
    world.is_unattended.set(false);
    world.comes_back("job_of_the_user", None);
    assert_eq!(world.given(), ["job_of_the_user"]);
}

/// Each engine is given it once. One that could not take it is given it again after a pause, or as soon as it opened the
/// project anew, and the next engine at once. It leaves when one took it, and not before.
#[test]
fn a_task_that_is_back_is_given_again_until_an_engine_took_it() {
    let mut world = World::new();
    world.openings.set(0);
    world.comes_back("job_1", None);
    assert_eq!(world.given(), NONE, "an engine works in no project it did not open");
    world.openings.set(1);
    assert_eq!(world.given(), ["job_1"]);
    world.h.clock.advance_millis(600_000);
    assert_eq!(world.given(), NONE, "it has it");

    let waited = [(); 5].map(|()| {
        world.says("job_1", 1, false);
        let seconds = (0..=600).find(|_| {
            let is_given = !world.given().is_empty();
            world.h.clock.advance_millis(1_000);
            is_given
        });
        seconds.expect("it is given again")
    });
    assert_eq!(waited, [1, 2, 4, 8, 120]);
    world.says("job_1", 1, false);
    assert_eq!(world.given(), NONE);
    world.openings.set(2);
    assert_eq!(world.given(), ["job_1"]);

    world.engine.set(2);
    assert_eq!(world.given(), ["job_1"], "the one before it may have gone without a word");
    world.says("job_1", 1, false);
    world.h.clock.advance_millis(600_000);
    assert_eq!(world.given(), NONE, "what that one says now is about nothing");
    assert_eq!(world.waits(), ["job_1"]);
    world.says("job_1", 2, true);
    for _ in 0..2 {
        assert_eq!((world.given(), world.waits()), (Vec::new(), Vec::new()));
        world.restarts();
    }
}

/// Between a look at what is due and the giving the user may want it to end, and the engine may be gone.
#[test]
fn a_task_is_given_only_as_long_as_it_is_there_and_counts_as_given_only_when_it_was_sent() {
    let world = World::new();
    world.comes_back("job_1", None);
    let (due, storage) = (world.due().unwrap(), world.h.storage.as_ref());
    world.jobs.give_back(&due, |_| false, world.now(), storage);
    assert_eq!(world.given(), NONE);
    world.h.clock.advance_millis(1_000);
    let due = world.due().unwrap();
    world.is_to_end("job_1");
    world.jobs.give_back(&due, |_| panic!("nobody goes on with it"), world.now(), storage);
    assert_eq!(world.waits(), NONE);
}

#[test]
fn those_that_are_back_go_one_round_at_a_time_and_to_no_other_account() {
    let world = World::new();
    world.comes_back("job_1", None);
    let mut follower = TaskFollower::default();
    let go = |follower: &TaskFollower, of: u64| {
        let due =
            world.asks(|engine, goes_on| follower.back_due(&world.jobs, &account(of), engine, goes_on, world.now()));
        due.map_or(0, |due| due.go.len())
    };
    assert_eq!((go(&follower, 1), go(&follower, 2)), (1, 0));
    follower.begun(Errand::Back);
    assert_eq!(go(&follower, 1), 0);
    follower.ended(Errand::Back);
    assert_eq!(go(&follower, 1), 1);
}
