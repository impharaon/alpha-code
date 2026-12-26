//! Automations the cloud starts, also while this computer is off. The cloud is asked first and the ledger
//! follows what it said; what the ledger then cannot hold is taken back in the cloud. What ran there is read
//! while the application is open, and the files it made are saved in the project.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use codepuppy_automation::{
    AutomationTask, CloudAnswer, CloudJobState, CloudOwner, CloudPass, CloudPlace, CloudRun, CloudTurn,
    DomainError as LedgerError, ScheduleSpec, TaskEdit, TaskOptions, cloud_cron,
};
use codepuppy_cloud::schedules::{FiredJob, KeptSchedule, PassedOver, ScheduleForm};
use codepuppy_cloud::{CloudFailure, DomainError as CloudError};
use codepuppy_contracts::entities::{ArtifactId, AutomationId, CloudJobId, CloudScheduleId, PreviewResourceRef};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::network::cloud::output::ProjectFolder;
use codepuppy_platform::network::cloud::runs::RunFolder;

use super::changes::Wish;
use super::*;
use crate::application::cloud::runs::{SavedFiles, save_answer, save_listed};
use crate::bindings::account::account_name;

/// Characters the cloud takes for a name.
const NAME_CHARS: usize = 64;
/// How often the cloud is asked for its schedules and what ran while a window shows them, and otherwise.
const LOOK_EVERY: Duration = Duration::from_secs(60);
const LOOK_SELDOM: Duration = Duration::from_secs(900);

/// What became of a request to the cloud, and what the ledger is told of it.
type Said<T> = Result<T, CloudError>;

/// Why the cloud did not do something, in words of the automations.
fn refusal(error: CloudError) -> HostError {
    let words = match &error {
        CloudError::Refused(CloudFailure::InvalidRequest { code }) => match code.as_deref() {
            Some("schedule_limit_reached") => Message::AutomationCloudLimit,
            Some("schedule_name_invalid") => Message::AutomationCloudName,
            Some("schedule_cron_invalid") => Message::AutomationCloudCron,
            Some("schedule_interval_too_tight") => Message::AutomationCloudTooTight,
            Some("control_envelope_too_large") => Message::AutomationCloudTooLong,
            _ => Message::AutomationCloudRefused,
        },
        CloudError::Refused(CloudFailure::NotFound) => Message::AutomationCloudGone,
        CloudError::Refused(CloudFailure::RateLimited) => Message::AutomationCloudRateLimited,
        CloudError::Unreachable => Message::AutomationCloudNoAnswer,
        _ => return error.into(),
    };
    HostError::OperationRefused(words)
}

/// Only the account called `name` can change it.
fn of_another(name: String) -> HostError {
    AutomationError::Domain(LedgerError::OfAnotherAccount(name)).into()
}

fn place_of(kept: &KeptSchedule, owner: &CloudOwner) -> CloudPlace {
    CloudPlace {
        schedule: kept.id.clone(),
        owner: owner.clone(),
        enabled: kept.enabled,
        next_due: kept.next_fire_at,
        stopped_by: kept.stopped_by.clone(),
        was_due: false,
    }
}

/// What the cloud is told of an automation.
fn form(name: &str, schedule: &ScheduleSpec, prompt: &str) -> Result<ScheduleForm, HostError> {
    let cron = cloud_cron(schedule).ok_or(HostError::OperationRefused(Message::AutomationCloudInterval))?;
    let name = name.trim().chars().take(NAME_CHARS).collect();
    Ok(ScheduleForm { name, cron, question: prompt.to_owned() })
}

/// Switches all of `turns` or none. What stands otherwise than before is returned in any case: a schedule
/// that could not be switched back stays as the cloud has it.
fn turn_all(desk: &CloudDesk, turns: Vec<CloudTurn>) -> (Vec<(AutomationId, KeptSchedule)>, Said<()>) {
    let turn = |schedule: &CloudScheduleId, on| desk.run(|jobs, plan, ctx| jobs.turn_schedule(schedule, on, plan, ctx));
    let mut turned: Vec<(CloudTurn, KeptSchedule)> = Vec::new();
    let mut failure = None;
    for next in turns {
        match turn(&next.schedule, next.on) {
            Ok(kept) => turned.push((next, kept)),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let Some(error) = failure else {
        return (turned.into_iter().map(|(turn, kept)| (turn.id, kept)).collect(), Ok(()));
    };
    let stand =
        turned.into_iter().map(|(CloudTurn { id, schedule, on }, kept)| (id, turn(&schedule, !on).unwrap_or(kept)));
    (stand.collect(), Err(error))
}

/// What the cloud says about its schedules and the runs it made.
struct News {
    kept: Vec<KeptSchedule>,
    runs: Vec<CloudRun>,
    /// What it did not start of the tasks that were due.
    passes: Vec<(AutomationId, Vec<CloudPass>)>,
    /// None is left that nobody here knows of.
    is_tidy: bool,
}

/// The automation of a schedule, as the ledger had it when the cloud was asked.
struct Kept {
    automation: AutomationId,
    project: Option<CanonicalDirectory>,
    was_due: bool,
}

/// What the ledger has of the cloud of one account.
struct OnRecord {
    owner: CloudOwner,
    tasks: BTreeMap<CloudScheduleId, Kept>,
    /// All tasks in the local ledger (including local-only tasks) so runs fired by an unheard or
    /// moved-home schedule can still be shown on their automation rather than dropped.
    local_tasks: Vec<(AutomationId, Option<CanonicalDirectory>)>,
    runs: BTreeMap<CloudJobId, CloudRun>,
    /// Automations the cloud may have made a schedule for without anybody hearing of it.
    unheard: Vec<AutomationId>,
}

/// Reads the schedules and what ran since `since`, and saves the files of the runs that ended. A run on record goes
/// on as it is there, also when its task has left the cloud. Runs of schedules not in `tasks` are never silently
/// dropped: runs matching a local automation are recorded and shown on it (and stopped if still active on an
/// unwanted schedule), while active jobs of orphaned schedules are stopped. Every unheard schedule not kept in the
/// ledger is ended with the account's current sign-in.
fn look(desk: &CloudDesk, since: UtcTimestamp, on_record: &OnRecord) -> Said<News> {
    let OnRecord { owner, tasks, local_tasks, runs: known, unheard } = on_record;
    let kept = desk.run(|jobs, plan, ctx| jobs.schedules(plan, ctx))?;
    let fired = desk.run(|jobs, plan, ctx| jobs.fired_jobs(since, plan, ctx))?;
    let is_left = |kept: &&KeptSchedule| !tasks.contains_key(&kept.id) && unheard.iter().any(|id| kept.is_of(id));
    let left_ids: BTreeSet<CloudScheduleId> = kept.iter().filter(is_left).map(|kept| kept.id.clone()).collect();
    let mut is_tidy = true;

    let mut open_runs: Vec<CloudRun> = known.values().filter(|run| !run.is_settled()).cloned().collect();
    let mut stop_jobs: Vec<CloudJobId> = Vec::new();
    let mut orphan_jobs: Vec<CloudJobId> = Vec::new();

    for FiredJob { schedule, job, at } in fired {
        if known.contains_key(&job) {
            continue;
        }
        if let Some(task) = tasks.get(&schedule) {
            open_runs.push(CloudRun {
                job,
                automation: task.automation.clone(),
                owner: owner.clone(),
                at,
                state: CloudJobState::Queued,
                project: task.project.clone(),
                answer: None,
                files: Vec::new(),
                missing: 0,
                awaits_files: false,
            });
        } else if let Some((local_id, project)) = kept
            .iter()
            .find(|kept| kept.id == schedule)
            .and_then(|kept| local_tasks.iter().find(|(id, _)| kept.is_of(id)))
        {
            if left_ids.contains(&schedule) {
                stop_jobs.push(job.clone());
            }
            open_runs.push(CloudRun {
                job,
                automation: local_id.clone(),
                owner: owner.clone(),
                at,
                state: CloudJobState::Queued,
                project: project.clone(),
                answer: None,
                files: Vec::new(),
                missing: 0,
                awaits_files: false,
            });
        } else {
            orphan_jobs.push(job);
        }
    }

    let mut runs = Vec::new();
    for run in open_runs {
        let said = desk.run(|jobs, plan, ctx| jobs.query(&run.job, plan, ctx));
        let mut state = match &said {
            _ if run.state.is_terminal() => run.state,
            Ok(status) => linked(status).state,
            // The cloud keeps no job for ever, and what it made is gone with it.
            Err(CloudError::Refused(CloudFailure::NotFound)) => CloudJobState::Failed,
            Err(_) => run.state,
        };
        if stop_jobs.contains(&run.job) && !state.is_terminal() {
            if desk.run(|jobs, plan, ctx| jobs.stop(&run.job, plan, ctx)).is_ok() {
                state = CloudJobState::Cancelling;
            } else {
                is_tidy = false;
            }
        }
        runs.push(if state == CloudJobState::Completed {
            save_made(desk, run, said.ok().and_then(|status| status.document()))
        } else {
            CloudRun { state, ..run }
        });
    }

    for job in orphan_jobs {
        match desk.run(|jobs, plan, ctx| jobs.query(&job, plan, ctx)) {
            Ok(status) if !linked(&status).state.is_terminal() => {
                if desk.run(|jobs, plan, ctx| jobs.stop(&job, plan, ctx)).is_err() {
                    is_tidy = false;
                }
            }
            Ok(_) | Err(CloudError::Refused(CloudFailure::NotFound)) => {}
            Err(_) => is_tidy = false,
        }
    }

    for schedule_id in &left_ids {
        if desk.run(|jobs, plan, ctx| jobs.end_schedule(schedule_id, plan, ctx)).is_err() {
            is_tidy = false;
        }
    }

    // One that does not answer now is asked again.
    let passed = |id: &CloudScheduleId| desk.run(|jobs, plan, ctx| jobs.passed_over(id, plan, ctx)).ok();
    let pass = |PassedOver { at, outcome: reason }| CloudPass { at, reason };
    let due = tasks.iter().filter(|(id, task)| task.was_due && kept.iter().any(|kept| kept.id == **id));
    let passes = due
        .filter_map(|(id, task)| Some((task.automation.clone(), passed(id)?.into_iter().map(pass).collect())))
        .collect();
    Ok(News { kept, runs, passes, is_tidy })
}

/// Saves what `run` `says` and the files it made in its project. What the cloud does not hand over now it is asked
/// for again, and until then that is said.
fn save_made(desk: &CloudDesk, run: CloudRun, says: Option<String>) -> CloudRun {
    let project = run.project.as_ref().and_then(|project| ProjectFolder::open(Path::new(project.as_str())).ok());
    let now = format_iso_utc(desk.clock.now_utc());
    let mut folder = project.and_then(|project| RunFolder::open(project, run.job.as_str(), now).ok());
    let saved = save_answer(folder.as_mut(), says.as_deref());
    let answer = says.and_then(|says| CloudAnswer::new(says, saved.is_some())).or(run.answer);
    let run = CloudRun { state: CloudJobState::Completed, answer, files: saved.into_iter().collect(), ..run };
    let listed = match desk.run(|jobs, plan, ctx| jobs.made(&run.job, plan, ctx)) {
        Ok(listed) => listed,
        // It keeps them no longer than the job.
        Err(CloudError::Refused(CloudFailure::NotFound)) => Vec::new(),
        Err(_) => return CloudRun { awaits_files: true, ..run },
    };
    let SavedFiles { paths, missing, awaits: awaits_files } = save_listed(desk, folder.as_mut(), &listed);
    CloudRun { files: run.files.into_iter().chain(paths).collect(), missing, awaits_files, ..run }
}

type AskCloud<T> = Box<dyn FnOnce(&CloudDesk) -> Said<T> + Send>;
type Answered = Arc<dyn Fn(&mut Own<'_, AutomationScope>, Result<(), HostError>) -> Option<HostError> + Send + Sync>;

/// One press that the cloud answers first.
struct Asked<T> {
    window: WindowId,
    press: Press,
    /// The automation the cloud is to start, which it may do without anybody hearing of it.
    makes: Option<AutomationId>,
    /// Asks the cloud.
    work: AskCloud<T>,
    /// Writes what it said to this account into the ledger.
    record: Box<dyn FnOnce(T, CloudOwner) -> LedgerChange + Send>,
    /// The schedule to end when that cannot be written, or the account has left by then.
    undo: fn(&T) -> Option<CloudScheduleId>,
    /// Says in the window how it ended.
    settled: Answered,
}

/// Nothing of it is taken back.
const fn stays<T>(_: &T) -> Option<CloudScheduleId> {
    None
}

/// Has the schedule that was `made` at `desk` ended there again, ONLY while `desk`'s account is still current.
fn end_again(effects: &mut Effects, made: Option<(Arc<CloudDesk>, CloudScheduleId)>) {
    if let Some((desk, schedule)) = made
        && desk.is_current()
    {
        effects.look_again(AutomationEffect::EndSchedule(desk, schedule));
    }
}

impl HostCore {
    /// The account that is signed in, as whose the cloud keeps what it is asked for now.
    fn cloud_owner(&self) -> Option<CloudOwner> {
        let snapshot = self.account.service()?.snapshot();
        let account = snapshot.account.clone()?;
        let name = account_name(&snapshot).or_else(|| Some(snapshot.summary.as_ref()?.display_name.trim().to_owned()));
        let name = name.filter(|name| !name.is_empty()).unwrap_or_else(|| account.as_str().to_owned());
        Some(CloudOwner { account, name })
    }

    /// Where the cloud keeps the automation `id`, which it is asked to change now.
    pub(super) fn cloud_place_now(&self, id: &AutomationId) -> Result<Option<CloudPlace>, HostError> {
        let Some(service) = self.automations().service() else { return Ok(None) };
        let place = service.cloud_place_for(id, self.account.signed_in().as_ref());
        Ok(place.map_err(AutomationError::Domain)?.cloned())
    }

    /// Asks the cloud what `asked` says, and has the ledger follow. Neither depends on an engine or a window.
    /// What is made in the cloud is recorded with its account BEFORE it is sent so any unclear end
    /// (`Unreachable`, `StaleEpoch`, account switch, or failed ledger write) is looked up and tidied up
    /// when that account returns, never with old credentials.
    fn ask_cloud<T: Send + 'static>(&mut self, asked: Asked<T>) -> Result<(), HostError> {
        let Asked { window, press, makes, work, record, undo, settled } = asked;
        let epoch = self.automation.changes.asked_under(window, &press).unwrap_or(self.account.epoch());
        let desk = Arc::new(self.free_cloud_desk_of(epoch)?);
        // Under an earlier account nothing is sent any more.
        let owner = self.cloud_owner();
        let makes = owner.as_ref().map(|owner| owner.account.clone()).zip(makes);
        if let Some(entry) = makes.clone() {
            self.automation.note_unheard(entry.clone());
            self.automation.in_flight_cloud_makes.push(entry.clone());
            let (acc, id) = entry;
            self.automation_job(AutomationJob::unasked(move |host, ids, clock| {
                host.in_ledger(ids, clock, |service, ctx| service.note_unheard_cloud_make(acc, id, ctx))
            }))
            .ok();
        }
        let (lost, unheard, submitted_makes) = (press.clone(), makes.clone(), makes.clone());
        let work = move || -> Settle<AutomationScope> {
            let said = work(&desk);
            Box::new(move |own, _, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                let made = said.as_ref().ok().and_then(undo).map(|made| (Arc::clone(&desk), made));
                let (said, owner) = match (said, owner) {
                    (Ok(said), Some(owner)) if made.is_none() || desk.is_current() => (said, owner),
                    (said, _) => {
                        own.finish_cloud_make(makes.as_ref());
                        let definite_refusal = desk.is_current()
                            && matches!(&said, Err(error) if !matches!(error, CloudError::Unreachable | CloudError::StaleEpoch));
                        if definite_refusal && let Some(entry) = &makes {
                            own.forget_unheard(entry, effects);
                        }
                        end_again(effects, made);
                        let failure = settled(own, Err(refusal(said.err().unwrap_or(CloudError::StaleEpoch))));
                        own.end_press(Some(window), Some(&press));
                        return failure;
                    }
                };
                let within: &[Scope] = if made.is_some() { &[Scope::Account] } else { &[] };
                let (unwritten, unheard, ended) = (made.clone(), made, press.clone());
                let (recorded_makes, lost_makes) = (makes.clone(), makes);
                let says = Arc::clone(&settled);
                let job = AutomationJob {
                    window: Some(window),
                    press: Some(press),
                    change: record(said, owner),
                    settled: Box::new(move |own, effects, result| {
                        own.finish_cloud_make(recorded_makes.as_ref());
                        if result.is_ok() {
                            if let Some(entry) = &recorded_makes {
                                own.unheard.retain(|kept| kept != entry);
                            }
                        } else {
                            end_again(effects, unwritten);
                        }
                        settled(own, result.map_err(HostError::from))
                    }),
                };
                let job = own.job(job, None).within(within).if_lost(move |own, standing, effects| {
                    own.finish_cloud_make(lost_makes.as_ref());
                    if !standing.is_current() {
                        says(own, Err(CloudError::StaleEpoch.into()));
                    } else {
                        end_again(effects, unheard);
                    }
                    own.end_press(Some(window), Some(&ended));
                    effects.look_again(AutomationEffect::ReadBack);
                });
                effects.go_on(job);
                None
            })
        };
        let job = Job::on(LaneName::Cloud, work).asked_in(window).within(&[]);
        let job = job.if_lost(move |own, _, _| {
            own.finish_cloud_make(unheard.as_ref());
            if let Some(entry) = unheard {
                own.note_unheard(entry);
            }
            own.end_press(Some(window), Some(&lost));
        });
        let submitted = self.submit(job);
        if submitted.is_err() {
            self.automation.finish_cloud_make(submitted_makes.as_ref());
        }
        Ok(submitted?)
    }

    /// The automation `id` as the cloud is told of it once `edit` is made.
    fn cloud_form(&self, id: &AutomationId, edit: &TaskEdit) -> Result<ScheduleForm, HostError> {
        let task = self.automations().service().and_then(|service| service.task(id));
        let task = task.ok_or(AutomationError::Domain(codepuppy_automation::DomainError::UnknownAutomation))?;
        form(
            edit.name.as_deref().unwrap_or(&task.name),
            edit.schedule.as_ref().unwrap_or(&task.schedule),
            edit.prompt.as_deref().unwrap_or(&task.prompt),
        )
    }

    /// Whether the cloud is to start an automation that is switched on or off.
    fn is_to_start(&self, enabled: bool) -> bool {
        enabled
            && !self.automations().service().is_some_and(codepuppy_automation::AutomationService::is_effectively_paused)
    }

    /// Makes `task` in the cloud, and then here.
    pub(super) fn make_in_cloud(
        &mut self,
        window: WindowId,
        task: AutomationTask,
        project: Option<CanonicalDirectory>,
        options: TaskOptions,
    ) -> Result<(), HostError> {
        let form = form(&task.name, &task.schedule, &task.prompt)?;
        let (id, made, on) = (task.id.clone(), task.id.clone(), self.is_to_start(task.enabled));
        self.ask_cloud(Asked {
            window,
            press: Press::Make,
            makes: Some(id.clone()),
            work: Box::new(move |desk| desk.run(|jobs, plan, ctx| jobs.make_schedule(&id, &form, on, plan, ctx))),
            record: Box::new(move |kept, owner| {
                Box::new(move |host, ids, clock| {
                    host.in_ledger(ids, clock, |service, ctx| {
                        service.add_in_cloud(task, project, options, place_of(&kept, &owner), ctx)
                    })
                })
            }),
            undo: |kept| Some(kept.id.clone()),
            settled: Arc::new(move |own, result| own.made(window, made.clone(), result)),
        })
    }

    /// Has the cloud start the automation `id` from now on.
    pub(super) fn move_to_cloud(&mut self, window: WindowId, id: AutomationId, ticket: u64) -> Result<(), HostError> {
        let form = self.cloud_form(&id, &TaskEdit::default())?;
        let enabled =
            self.automations().service().and_then(|service| service.task(&id)).is_some_and(|task| task.enabled);
        let (moved, on) = (id.clone(), self.is_to_start(enabled));
        self.ask_cloud(Asked {
            window,
            press: Press::Save(ticket),
            makes: Some(id.clone()),
            work: Box::new(move |desk| desk.run(|jobs, plan, ctx| jobs.make_schedule(&moved, &form, on, plan, ctx))),
            record: Box::new(move |kept, owner| {
                Box::new(move |host, ids, clock| {
                    host.in_ledger(ids, clock, |service, ctx| {
                        service.move_task(&id, Some(place_of(&kept, &owner)), ctx)
                    })
                })
            }),
            undo: |kept| Some(kept.id.clone()),
            settled: Arc::new(move |own, result| own.saved(window, ticket, result)),
        })
    }

    /// Has this computer start the automation `id` again, which the cloud keeps at `place`.
    pub(super) fn move_home(
        &mut self,
        window: WindowId,
        id: AutomationId,
        place: CloudPlace,
        ticket: u64,
    ) -> Result<(), HostError> {
        self.ask_cloud(Asked {
            window,
            press: Press::Save(ticket),
            makes: None,
            work: Box::new(move |desk| desk.run(|jobs, plan, ctx| jobs.end_schedule(&place.schedule, plan, ctx))),
            record: Box::new(move |(), _| {
                Box::new(move |host, ids, clock| {
                    host.in_ledger(ids, clock, |service, ctx| service.move_task(&id, None, ctx))
                })
            }),
            undo: stays,
            settled: Arc::new(move |own, result| own.saved(window, ticket, result)),
        })
    }

    /// Changes the automation `id`, which the cloud keeps at `place`, as `edit` says.
    pub(super) fn change_in_cloud(
        &mut self,
        window: WindowId,
        id: AutomationId,
        place: CloudPlace,
        edit: TaskEdit,
        ticket: u64,
    ) -> Result<(), HostError> {
        let (form, timed_anew) = (self.cloud_form(&id, &edit)?, edit.schedule.is_some());
        self.ask_cloud(Asked {
            window,
            press: Press::Save(ticket),
            makes: None,
            work: Box::new(move |desk| {
                desk.run(|jobs, plan, ctx| jobs.change_schedule(&place.schedule, &form, timed_anew, plan, ctx))
            }),
            record: Box::new(move |kept, owner| {
                Box::new(move |host, ids, clock| {
                    host.in_ledger(ids, clock, |service, ctx| {
                        service.update_task(&id, edit, ctx)?;
                        service.move_task(&id, Some(place_of(&kept, &owner)), ctx)
                    })
                })
            }),
            undo: stays,
            settled: Arc::new(move |own, result| own.saved(window, ticket, result)),
        })
    }

    /// Switches the automation `id` on or off, where it is kept. One the cloud does not have any more is made
    /// there again when it is switched on.
    pub(super) fn turn_automation(
        &mut self,
        window: WindowId,
        id: AutomationId,
        enabled: bool,
    ) -> Result<(), HostError> {
        self.in_turn(window, Wish::Turn { id, enabled })
    }

    pub(super) fn turn_where_it_is(
        &mut self,
        window: WindowId,
        id: AutomationId,
        enabled: bool,
    ) -> Result<(), HostError> {
        let press = Press::Enable(id.clone());
        let on = self.is_to_start(enabled);
        let Some(place) = self.cloud_place_now(&id)?.filter(|place| on || !place.is_gone()) else {
            return self.automation_job(AutomationJob::pressed(window, press, move |host, ids, clock| {
                host.set_enabled(&id, enabled, ids, clock)
            }));
        };
        let anew = if place.is_gone() { Some(self.cloud_form(&id, &TaskEdit::default())?) } else { None };
        let turned = id.clone();
        self.ask_cloud(Asked {
            window,
            press,
            makes: anew.is_some().then(|| id.clone()),
            work: Box::new(move |desk| {
                desk.run(|jobs, plan, ctx| match &anew {
                    Some(form) => jobs.make_schedule(&turned, form, on, plan, ctx).map(|kept| (kept, true)),
                    None => jobs.turn_schedule(&place.schedule, on, plan, ctx).map(|kept| (kept, false)),
                })
            }),
            record: Box::new(move |(kept, _), owner| {
                Box::new(move |host, ids, clock| {
                    host.in_ledger(ids, clock, |service, ctx| {
                        service.set_enabled(&id, enabled, ctx)?;
                        service.move_task(&id, Some(place_of(&kept, &owner)), ctx)
                    })
                })
            }),
            undo: |(kept, is_new)| is_new.then(|| kept.id.clone()),
            settled: Arc::new(|_, result| result.err()),
        })
    }

    /// Pauses all automations, or lets them go on. A second press waits for the first.
    pub(in crate::application) fn pause_automations(
        &mut self,
        window: WindowId,
        paused: bool,
    ) -> Result<(), HostError> {
        if !self.begins(window, &Press::PauseAll)? {
            return Ok(());
        }
        let begun = self.in_turn(window, Wish::Pause(paused));
        self.has_begun(window, &Press::PauseAll, begun)
    }

    /// The same here and in the cloud, which switches all of its own or none. Those another account has there stay
    /// as they are, which is said. Persists the pause wish on disk first so nothing waiting starts while the cloud
    /// request is in flight, and takes the wish back if the cloud refuses.
    pub(super) fn pause_on_both_sides(&mut self, window: WindowId, paused: bool) -> Result<(), HostError> {
        let asker = self.account.signed_in();
        let service = self.automations().service();
        let (turns, elsewhere) =
            service.map(|service| service.turns_in_cloud(paused, asker.as_ref())).unwrap_or_default();
        if turns.is_empty() {
            let change = move |host: &mut AutomationHost, ids: &dyn IdMintPort, clock: &dyn ClockPort| {
                host.set_paused(paused, ids, clock)
            };
            let mut job = AutomationJob::pressed(window, Press::PauseAll, change);
            job.settled = Box::new(move |_, _, result| failure_of(result).or(elsewhere.map(of_another)));
            return self.automation_job(job);
        }
        let epoch = self.automation.changes.asked_under(window, &Press::PauseAll).unwrap_or(self.account.epoch());
        let desk = Arc::new(self.free_cloud_desk_of(epoch)?);
        let owner = self.cloud_owner();
        let pre_write = AutomationJob {
            window: Some(window),
            press: None,
            change: Box::new(move |host, ids, clock| {
                host.in_ledger(ids, clock, |service, ctx| service.begin_pause_wish(paused, ctx))
            }),
            settled: Box::new(move |own, effects, pre_result| {
                if let Err(error) = pre_result {
                    own.end_press(Some(window), Some(&Press::PauseAll));
                    return Some(error.into());
                }
                let cloud_work = move || -> Settle<AutomationScope> {
                    let (stand, turned) = turn_all(&desk, turns);
                    Box::new(move |own, _, effects| {
                        effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                        let is_current = desk.is_current();
                        let refused_err = if is_current { turned.err() } else { Some(CloudError::StaleEpoch) };
                        let succeeded = refused_err.is_none();
                        let settle_elsewhere = elsewhere;
                        let finish = AutomationJob {
                            window: Some(window),
                            press: Some(Press::PauseAll),
                            change: Box::new(move |host, ids, clock| {
                                host.in_ledger(ids, clock, |service, ctx| {
                                    if is_current && let Some(owner) = &owner {
                                        for (id, kept) in stand {
                                            service.move_task(&id, Some(place_of(&kept, owner)), ctx)?;
                                        }
                                    }
                                    service.finish_pause_wish(paused, succeeded, ctx)
                                })
                            }),
                            settled: Box::new(move |_, _, result| {
                                refused_err
                                    .map(refusal)
                                    .or_else(|| failure_of(result))
                                    .or_else(|| settle_elsewhere.map(of_another))
                            }),
                        };
                        let finish = own.job(finish, None).if_lost(move |own, _, effects| {
                            let rollback = AutomationJob::unasked(move |host, ids, clock| {
                                host.in_ledger(ids, clock, |service, ctx| service.finish_pause_wish(paused, false, ctx))
                            });
                            effects.go_on(own.job(rollback, None));
                            own.end_press(Some(window), Some(&Press::PauseAll));
                            effects.look_again(AutomationEffect::ReadBack);
                        });
                        effects.go_on(finish);
                        None
                    })
                };
                let cloud_job = Job::on(LaneName::Cloud, cloud_work).asked_in(Some(window)).within(&[]).if_lost(
                    move |own, _, effects| {
                        let rollback = AutomationJob::unasked(move |host, ids, clock| {
                            host.in_ledger(ids, clock, |service, ctx| service.finish_pause_wish(paused, false, ctx))
                        });
                        effects.go_on(own.job(rollback, None));
                        own.end_press(Some(window), Some(&Press::PauseAll));
                    },
                );
                effects.go_on(cloud_job);
                None
            }),
        };
        self.sync_automation_context();
        let pre_write = self.automation.job(pre_write, None).if_lost(move |own, _, effects| {
            own.end_press(Some(window), Some(&Press::PauseAll));
            effects.look_again(AutomationEffect::ReadBack);
        });
        Ok(self.submit(pre_write)?)
    }

    /// Removes the automation `id`, from the cloud first when that keeps it: it would go on there.
    pub(super) fn remove_automation(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        self.in_turn(window, Wish::Remove(id))
    }

    pub(super) fn remove_where_it_is(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        let place = self.cloud_place_now(&id)?.filter(|place| !place.is_gone());
        let Some(place) = place else { return self.delete_automation(window, id) };
        let gone = id.clone();
        self.ask_cloud(Asked {
            window,
            press: Press::Remove(id.clone()),
            makes: None,
            work: Box::new(move |desk| desk.run(|jobs, plan, ctx| jobs.end_schedule(&place.schedule, plan, ctx))),
            record: Box::new(move |(), _| Box::new(move |host, ids, clock| host.delete(&id, ids, clock))),
            undo: stays,
            settled: Arc::new(move |own, result| {
                if result.is_ok() {
                    own.left_by_all(&gone);
                }
                result.err()
            }),
        })
    }

    /// Ends a schedule that no automation has, ONLY while the desk's account is still current.
    /// The matching `unheard` entry stays until `look()` confirms the schedule is gone from the cloud.
    pub(super) fn end_schedule(&mut self, desk: Arc<CloudDesk>, schedule: CloudScheduleId) {
        if !desk.is_current() {
            return;
        }
        let end = move || -> Settle<AutomationScope> {
            if desk.is_current() {
                desk.take_back(&schedule);
            }
            Box::new(move |_, _, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                None
            })
        };
        self.submit(Job::on(LaneName::Cloud, end).within(&[])).ok();
    }

    /// Reads now and then how the cloud keeps the automations and what it ran. Returns whether it asked.
    pub(super) fn follow_cloud_schedules(&mut self) -> bool {
        let (view, now) = (self.automations(), self.kernel.clock.now_utc());
        let (Some(service), Some(owner)) = (view.service(), self.cloud_owner()) else { return false };
        let runs: BTreeMap<_, _> =
            service.cloud_runs_of(&owner.account).map(|run| (run.job.clone(), run.clone())).collect();
        let tasks: BTreeMap<_, _> = service
            .in_cloud_of(&owner.account)
            .map(|(id, place)| {
                let project = service.workspace_directory(id).cloned();
                (place.schedule.clone(), Kept { automation: id.clone(), project, was_due: place.was_due_by(now) })
            })
            .collect();
        let local_tasks: Vec<_> =
            service.tasks().map(|task| (task.id.clone(), service.workspace_directory(&task.id).cloned())).collect();
        let mut unheard: Vec<AutomationId> = Vec::new();
        for (asker, id) in self
            .automation
            .unheard
            .iter()
            .chain(service.unheard_cloud_makes().iter())
            .filter(|(asker, _)| *asker == owner.account)
        {
            let in_flight = self
                .automation
                .in_flight_cloud_makes
                .iter()
                .any(|(flight_acc, flight_id)| flight_acc == asker && flight_id == id);
            if !in_flight && !unheard.contains(id) {
                unheard.push(id.clone());
            }
        }
        let is_any = !tasks.is_empty() || !unheard.is_empty() || runs.values().any(|run| !run.is_settled());
        if !is_any || self.windows.ids().is_empty() || !self.start.account_known() {
            return false;
        }
        let since = service.cloud_runs_since(&owner.account, now);
        let is_shown = !self.windows.on_page(Surface::Automations).is_empty();
        let pause = if is_shown { LOOK_EVERY } else { LOOK_SELDOM };
        let Some(turn) = view.take_schedule_look(self.kernel.clock.as_ref(), self.account.epoch(), pause) else {
            return false;
        };
        let Ok(desk) = self.free_cloud_desk() else { return false };
        let on_record = OnRecord { owner, tasks, local_tasks, runs, unheard };
        let work = move || -> Settle<AutomationScope> {
            let news = look(&desk, since, &on_record);
            let OnRecord { owner, unheard, .. } = on_record;
            Box::new(move |own, standing, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                let News { kept, runs, passes, is_tidy } = news.ok().filter(|_| standing.is_current())?;
                if is_tidy {
                    own.unheard.retain(|(asker, id)| *asker != owner.account || !unheard.contains(id));
                }
                let clear_unheard = if is_tidy { unheard } else { Vec::new() };
                let places: Vec<_> = kept.iter().map(|kept| place_of(kept, &owner)).collect();
                let mut job = AutomationJob::unasked(move |host, ids, clock| {
                    host.in_ledger(ids, clock, |service, ctx| {
                        service.cloud_has(&owner.account, &places, ctx);
                        if !clear_unheard.is_empty() {
                            service.clear_unheard_cloud_makes(&owner.account, &clear_unheard, ctx).ok();
                        }
                        service.record_cloud_passes(passes, ctx)?;
                        service.record_cloud_runs(runs, ctx)
                    })
                });
                job.settled = Box::new(move |_, _, _| {
                    drop(turn);
                    None
                });
                effects.go_on(own.job(job, None));
                None
            })
        };
        self.submit(Job::on(LaneName::Cloud, work).within(&[Scope::Account])).is_ok()
    }

    /// Asks the cloud now for the files of the run `job` it did not hand over before. A look that is on its way
    /// does that. Only the account it ran for has them.
    pub(super) fn fetch_cloud_files(&mut self, job: &CloudJobId) -> Result<(), HostError> {
        let view = self.automations();
        let Some(service) = view.service() else { return Ok(()) };
        service.cloud_run_for(job, self.account.signed_in().as_ref()).map_err(AutomationError::Domain)?;
        self.automations().look_at_schedules_now();
        self.follow_cloud_schedules();
        Ok(())
    }

    /// Shows what the run `job` of the cloud found out, or else its first file, in the project that was saved in.
    pub(super) fn open_cloud_files(&mut self, window: WindowId, job: &CloudJobId) -> Result<(), HostError> {
        let no_report = || AutomationError::Domain(LedgerError::NoReport);
        let service = self.automations().service().ok_or_else(no_report)?;
        let run = service.cloud_run(job).ok_or_else(no_report)?;
        if let Some(text) = run.answer.as_ref().and_then(|answer| answer.text.clone()) {
            let automation = run.automation.clone();
            let artifact_id = ArtifactId::new("answer").map_err(|_| no_report())?;
            let report = PreviewResourceRef::RunArtifact { job_id: job.clone(), artifact_id };
            if self.automation.report(&report).is_none() {
                self.own::<AutomationScope>().keep_report(window, automation, report.clone(), text);
            } else {
                self.own::<AutomationScope>().attach_report(window, &report);
            }
            return self.show_report(window, report);
        }
        let (project, file) = run.project.clone().zip(run.files.first().cloned()).ok_or_else(no_report)?;
        self.show_file_of(window, project, file);
        Ok(())
    }
}
