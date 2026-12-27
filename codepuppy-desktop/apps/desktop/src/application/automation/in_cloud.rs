//! Automations the cloud starts, also while this computer is off. The cloud is asked first and the ledger
//! follows what it said; what the ledger then cannot hold is taken back in the cloud. What ran there is read
//! while the application is open, and the files it made are saved in the project.

use std::path::Path;
use std::time::Duration;

use codepuppy_automation::{
    AutomationContext, AutomationService, AutomationTask, BeginCloudWish, CloudJobState, CloudLedgerRecord,
    CloudLookUpdate, CloudOwner, CloudPass, CloudPlace, CloudRun, CloudTaskWish, CloudTurn, CloudWish, CloudWishAnswer,
    DomainError as LedgerError, InFlightCloudWishes, OpenCloudWish, OpenCloudWishAction, OrphanRemaining, ScheduleSpec,
    SettledCloudWish, TaskEdit, TaskOptions, cloud_cron,
};
use codepuppy_cloud::schedules::{
    KeptSchedule, OrphanProgress, OrphanSchedule, PassedOver, ScheduleCreation, ScheduleForm,
};
use codepuppy_cloud::{CloudFailure, DomainError as CloudError};
use codepuppy_contracts::entities::{
    AccountId, ArtifactId, AutomationId, CloudJobId, CloudScheduleId, PreviewResourceRef,
};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::network::cloud::output::ProjectFolder;
use codepuppy_platform::network::cloud::runs::RunFolder;

use super::changes::Wish;
use super::*;
use crate::application::cloud::runs::{SavedFiles, save_answer, save_listed};
use crate::bindings::account::account_name;
use crate::bindings::automation::cloud_schedule_refusal as refusal;

const LOOK_EVERY: Duration = Duration::from_secs(60);
const LOOK_SELDOM: Duration = Duration::from_secs(900);
type Said<T> = Result<T, CloudError>;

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
        wish: None,
    }
}

/// What the cloud is told of an automation.
fn form(name: &str, schedule: &ScheduleSpec, prompt: &str) -> Result<ScheduleForm, HostError> {
    let cron = cloud_cron(schedule).ok_or(HostError::OperationRefused(Message::AutomationCloudInterval))?;
    Ok(ScheduleForm::for_task(name, cron, prompt))
}

fn orphan_remaining(progress: OrphanProgress) -> OrphanRemaining {
    match progress {
        OrphanProgress::Gone => None,
        OrphanProgress::Remaining { schedule, jobs } => Some((schedule, jobs)),
    }
}

fn query_and_save_run(desk: &CloudDesk, run: CloudRun) -> CloudRun {
    let said = desk.run(|jobs, plan, ctx| jobs.query(&run.job, plan, ctx));
    let state = match &said {
        _ if run.state.is_terminal() => run.state,
        Ok(status) => linked(status).state,
        Err(CloudError::Refused(CloudFailure::NotFound)) => CloudJobState::Failed,
        Err(_) => run.state,
    };
    if state == CloudJobState::Completed {
        save_made(desk, run, said.ok().and_then(|status| status.document()))
    } else {
        CloudRun { state, ..run }
    }
}

/// Reads the schedules and what ran since `on_record.since`, saves files of runs that ended, and reconciles
/// this machine's open wishes (`orphans`, `Remove`, `BringHome`, `pause_wish`). Other machines' schedules stay untouched.
fn look(desk: &CloudDesk, on_record: &CloudLedgerRecord) -> Said<CloudLookUpdate> {
    let mut kept = desk.run(|jobs, plan, ctx| jobs.schedules(plan, ctx))?;
    let fired = desk.run(|jobs, plan, ctx| jobs.fired_jobs(on_record.since, plan, ctx))?;
    let fired_triples: Vec<_> = fired.iter().map(|f| (f.schedule.clone(), f.job.clone(), f.at)).collect();
    let open_runs =
        on_record.open_runs_with_fired(&fired_triples, |sid, auto| kept.iter().any(|k| &k.id == sid && k.is_of(auto)));
    let runs: Vec<CloudRun> = open_runs.into_iter().map(|run| query_and_save_run(desk, run)).collect();
    let reconcile = |orphan: OrphanSchedule, kept: &[KeptSchedule]| {
        desk.run(|jobs, plan, ctx| Ok(jobs.reconcile_orphan(&orphan, kept, &fired, plan, ctx)))
            .unwrap_or(OrphanProgress::Remaining { schedule: orphan.schedule, jobs: orphan.jobs })
    };
    let orphans = on_record
        .active_orphans(|auto, tasks| kept.iter().any(|k| tasks.contains_key(&k.id) && k.is_of(auto)))
        .into_iter()
        .map(|o| {
            let orphan =
                OrphanSchedule { automation: o.automation.clone(), schedule: o.schedule.clone(), jobs: o.jobs.clone() };
            (o.automation.clone(), orphan_remaining(reconcile(orphan, &kept)))
        })
        .collect();

    let mut removed_wishes = Vec::new();
    let mut brought_home = Vec::new();
    for (sid, task) in &on_record.tasks {
        match &task.wish {
            Some(CloudTaskWish::Remove { jobs }) => {
                let orphan = OrphanSchedule {
                    automation: task.automation.clone(),
                    schedule: Some(sid.clone()),
                    jobs: jobs.clone(),
                };
                let progress = reconcile(orphan, &kept);
                if progress == OrphanProgress::Gone {
                    kept.retain(|k| &k.id != sid);
                }
                removed_wishes.push((task.automation.clone(), orphan_remaining(progress)));
            }
            Some(CloudTaskWish::BringHome) if desk.run(|j, p, c| j.end_schedule(sid, p, c)).is_ok() => {
                kept.retain(|k| &k.id != sid);
                brought_home.push(task.automation.clone());
            }
            _ => {}
        }
    }

    let pause_settled = on_record.pause_wish.and_then(|want| {
        let state: Vec<_> = kept.iter().map(|k| (k.id.clone(), k.enabled, k.stopped_by.is_some())).collect();
        let turns = on_record.pause_turns(want, &state);
        if turns.is_empty() {
            return Some((want, true));
        }
        let (stand, res) =
            desk.run(|j, p, c| Ok(j.turn_schedules(&turns, p, c))).unwrap_or_else(|e| (Vec::new(), Err(e)));
        for (_, updated) in stand {
            if let Some(slot) = kept.iter_mut().find(|k| k.id == updated.id) {
                *slot = updated;
            }
        }
        match res {
            Ok(()) => Some((want, true)),
            Err(CloudError::Refused(_)) => Some((want, false)),
            Err(_) => None,
        }
    });

    let kept_ids: Vec<_> = kept.iter().map(|k| k.id.clone()).collect();
    let pass = |PassedOver { at, outcome: reason }| CloudPass { at, reason };
    let passes = on_record
        .due_schedules(&kept_ids)
        .into_iter()
        .filter_map(|(auto, sid)| {
            let list = desk.run(|jobs, plan, ctx| jobs.passed_over(&sid, plan, ctx)).ok()?;
            Some((auto, list.into_iter().map(pass).collect()))
        })
        .collect();
    let places = kept.iter().map(|kept| place_of(kept, &on_record.owner)).collect();
    Ok(CloudLookUpdate { places, orphans, removed_wishes, brought_home, pause_settled, passes, runs })
}

/// Saves what `run` `says` and the files it made in its project. What the cloud does not hand over now, or what
/// cannot be written while the local project folder is unopenable, is waited for and tried again.
fn save_made(desk: &CloudDesk, run: CloudRun, says: Option<String>) -> CloudRun {
    let project = run.project.as_ref().and_then(|project| ProjectFolder::open(Path::new(project.as_str())).ok());
    let now = format_iso_utc(desk.clock.now_utc());
    let mut folder = project.and_then(|project| RunFolder::open(project, run.job.as_str(), now).ok());
    let saved = save_answer(desk, folder.as_mut(), says.as_deref().or_else(|| run.answer.as_ref()?.text.as_deref()));
    let run = run.with_completed_answer(says, saved);
    let listed = match desk.run(|jobs, plan, ctx| jobs.made(&run.job, plan, ctx)) {
        Ok(listed) => listed,
        Err(CloudError::Refused(CloudFailure::NotFound)) => {
            let pending = run.pending_files;
            return run.with_files_lost(pending);
        }
        Err(_) => return run.with_cloud_wait(),
    };
    if run.project.is_none() {
        return run.with_files_lost(listed.len() as u32);
    }
    let SavedFiles { paths, missing, awaits, local_blocked } = save_listed(desk, folder.as_mut(), &listed);
    run.with_saved_files(listed.len(), paths, missing, awaits, local_blocked)
}

enum CloudOutcome<T> {
    Done(T),
    CertainlyNotMade(CloudError),
    Failed(CloudError),
}

impl<T> From<Said<T>> for CloudOutcome<T> {
    fn from(result: Said<T>) -> Self {
        result.map_or_else(Self::Failed, Self::Done)
    }
}

impl From<ScheduleCreation> for CloudOutcome<KeptSchedule> {
    fn from(creation: ScheduleCreation) -> Self {
        match creation {
            ScheduleCreation::Made(kept) => Self::Done(kept),
            ScheduleCreation::CertainlyNotMade(error) => Self::CertainlyNotMade(error),
            ScheduleCreation::Unclear(error) => Self::Failed(error),
        }
    }
}

type AskCloud<T> = Box<dyn FnOnce(&CloudDesk) -> CloudOutcome<T> + Send>;
type Answered = Arc<dyn Fn(&mut Own<'_, AutomationScope>, Result<(), HostError>) -> Option<HostError> + Send + Sync>;

/// One press that the cloud answers first.
struct Asked<T> {
    window: WindowId,
    press: Press,
    makes: Option<AutomationId>,
    work: AskCloud<T>,
    record: Box<dyn FnOnce(T, CloudOwner) -> LedgerChange + Send>,
    undo: fn(&T) -> Option<CloudScheduleId>,
    settled: Answered,
}

const fn stays<T>(_: &T) -> Option<CloudScheduleId> {
    None
}

fn in_ledger_change(
    act: impl FnOnce(&mut AutomationService, &AutomationContext<'_>) -> Result<(), LedgerError> + Send + 'static,
) -> LedgerChange {
    Box::new(move |host, ids, clock| host.in_ledger(ids, clock, act))
}

fn save_unasked(
    own: &Own<'_, AutomationScope>,
    effects: &mut Effects,
    act: impl FnOnce(&mut AutomationService, &AutomationContext<'_>) -> Result<(), LedgerError> + Send + 'static,
) {
    effects.go_on(own.job(AutomationJob::unasked(in_ledger_change(act)), None));
}

fn execute_open_wish(desk: &CloudDesk, wish: OpenCloudWish) -> Said<(CloudWishAnswer, Option<CloudError>)> {
    match wish.action {
        OpenCloudWishAction::PauseAll { paused, turns } => {
            let pairs: Vec<_> = turns.into_iter().map(|CloudTurn { id, schedule, on }| (id, schedule, on)).collect();
            let (stand, turned) =
                desk.run(|j, p, c| Ok(j.turn_schedules(&pairs, p, c))).unwrap_or_else(|e| (Vec::new(), Err(e)));
            let places = stand.into_iter().map(|(id, kept)| (id, place_of(&kept, &wish.owner))).collect();
            let err = turned.err();
            Ok((CloudWishAnswer::PauseAll { paused, places, succeeded: err.is_none(), elsewhere: wish.elsewhere }, err))
        }
        OpenCloudWishAction::Remove(snap) => {
            let (kept, fired) =
                (desk.run(|j, p, c| j.schedules(p, c))?, desk.run(|j, p, c| j.fired_jobs(snap.since, p, c))?);
            let triples: Vec<_> = fired.iter().map(|f| (f.schedule.clone(), f.job.clone(), f.at)).collect();
            let runs = snap.open_and_fired(&triples).into_iter().map(|r| query_and_save_run(desk, r)).collect();
            let schedule = (!snap.place.is_gone()).then(|| snap.place.schedule.clone());
            let orphan = OrphanSchedule { automation: snap.id.clone(), schedule, jobs: snap.remove_jobs() };
            let progress = desk.run(|j, p, c| Ok(j.reconcile_orphan(&orphan, &kept, &fired, p, c)))?;
            Ok((CloudWishAnswer::Remove { id: snap.id, remaining: orphan_remaining(progress), runs }, None))
        }
        OpenCloudWishAction::BringHome(snap) => {
            let fired = desk.run(|jobs, plan, c| jobs.fired_jobs(snap.since, plan, c))?;
            let triples: Vec<_> = fired.into_iter().map(|f| (f.schedule, f.job, f.at)).collect();
            let runs = snap.newly_fired(&triples).into_iter().map(|r| query_and_save_run(desk, r)).collect();
            desk.run(|jobs, plan, c| jobs.end_schedule(&snap.place.schedule, plan, c))?;
            Ok((CloudWishAnswer::BringHome { id: snap.id, runs }, None))
        }
    }
}

fn reconcile_orphan_now(effects: &mut Effects, desk: Arc<CloudDesk>, account: AccountId, orphan: OrphanSchedule) {
    let _ = CloudDesk::take_back;
    if !desk.is_current() {
        return;
    }
    let job = Job::on(LaneName::Cloud, move || -> Settle<AutomationScope> {
        let progress = desk
            .is_current()
            .then(|| {
                desk.run(|jobs, plan, ctx| {
                    let kept = jobs.schedules(plan, ctx).unwrap_or_default();
                    let fired = jobs.fired_jobs(UtcTimestamp::from_epoch_millis(0), plan, ctx).unwrap_or_default();
                    Ok(jobs.reconcile_orphan(&orphan, &kept, &fired, plan, ctx))
                })
                .ok()
            })
            .flatten();
        Box::new(move |own, standing, effects| {
            effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
            if let Some(progress) = progress.filter(|_| standing.is_current()) {
                let (auto_id, rem) = (orphan.automation, orphan_remaining(progress));
                save_unasked(own, effects, move |s, c| s.apply_orphan_outcome(&account, &auto_id, rem, c));
            }
            None
        })
    });
    effects.go_on(job.within(&[]));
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

    fn ask_cloud<T: Send + 'static>(&mut self, asked: Asked<T>) -> Result<(), HostError> {
        let Asked { window, press, makes, work, record, undo, settled } = asked;
        let epoch = self.automation.changes.asked_under(window, &press).unwrap_or(self.account.epoch());
        let desk = Arc::new(self.free_cloud_desk_of(epoch)?);
        let owner = self.cloud_owner();
        let makes = owner.as_ref().map(|owner| owner.account.clone()).zip(makes);
        let (cloud_lost_press, cloud_lost_makes) = (press.clone(), makes.clone());
        let (cloud_makes, cloud_settled, cloud_press) = (makes.clone(), Arc::clone(&settled), press.clone());
        let cloud_work = move || -> Settle<AutomationScope> {
            let outcome = work(&desk);
            Box::new(move |own, _, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                let fail_with = |own: &mut Own<'_, AutomationScope>, err: CloudError| {
                    own.finish_cloud_make(cloud_makes.as_ref());
                    let failure = cloud_settled(own, Err(refusal(err)));
                    own.end_press(Some(window), Some(&cloud_press));
                    failure
                };
                let (said, owner, made_id) = match (outcome, owner) {
                    (CloudOutcome::Done(said), Some(owner)) => {
                        let made_id = undo(&said);
                        if made_id.is_none() || desk.is_current() {
                            (said, owner, made_id)
                        } else {
                            if let (Some((acc, auto_id)), Some(sch)) = (cloud_makes.clone(), made_id) {
                                save_unasked(own, effects, move |s, c| {
                                    s.update_pending_cloud_schedule(&acc, &auto_id, Some(sch), Vec::new(), c)
                                });
                            }
                            return fail_with(own, CloudError::StaleEpoch);
                        }
                    }
                    (CloudOutcome::CertainlyNotMade(error), _) => {
                        if desk.is_current()
                            && let Some((acc, auto_id)) = cloud_makes.clone()
                        {
                            save_unasked(own, effects, move |s, c| s.clear_pending_cloud_schedule(&acc, &auto_id, c));
                        }
                        return fail_with(own, if desk.is_current() { error } else { CloudError::StaleEpoch });
                    }
                    (CloudOutcome::Failed(error), _) => {
                        return fail_with(own, if desk.is_current() { error } else { CloudError::StaleEpoch });
                    }
                    (CloudOutcome::Done(_), None) => return fail_with(own, CloudError::StaleEpoch),
                };
                let within: &[Scope] = if made_id.is_some() { &[Scope::Account] } else { &[] };
                let (recorded_makes, lost_makes) = (cloud_makes.clone(), cloud_makes);
                let (unwritten_desk, lost_desk) = (Arc::clone(&desk), Arc::clone(&desk));
                let (unwritten_id, lost_id, ended) = (made_id.clone(), made_id, cloud_press.clone());
                let says = Arc::clone(&cloud_settled);
                let job = AutomationJob {
                    window: Some(window),
                    press: Some(cloud_press),
                    change: record(said, owner),
                    settled: Box::new(move |own, effects, result| {
                        own.finish_cloud_make(recorded_makes.as_ref());
                        if result.is_err()
                            && let (Some((acc, auto_id)), Some(sch)) = (recorded_makes, unwritten_id)
                        {
                            let orphan = OrphanSchedule { automation: auto_id, schedule: Some(sch), jobs: Vec::new() };
                            reconcile_orphan_now(effects, unwritten_desk, acc, orphan);
                        }
                        cloud_settled(own, result.map_err(HostError::from))
                    }),
                };
                let job = own.job(job, None).within(within).if_lost(move |own, standing, effects| {
                    own.finish_cloud_make(lost_makes.as_ref());
                    if !standing.is_current() {
                        if let (Some((acc, auto_id)), Some(sch)) = (lost_makes, lost_id) {
                            save_unasked(own, effects, move |s, c| {
                                s.update_pending_cloud_schedule(&acc, &auto_id, Some(sch), Vec::new(), c)
                            });
                        }
                        says(own, Err(CloudError::StaleEpoch.into()));
                    } else if let (Some((acc, auto_id)), Some(sch)) = (lost_makes, lost_id) {
                        let orphan = OrphanSchedule { automation: auto_id, schedule: Some(sch), jobs: Vec::new() };
                        reconcile_orphan_now(effects, lost_desk, acc, orphan);
                    }
                    own.end_press(Some(window), Some(&ended));
                    effects.look_again(AutomationEffect::ReadBack);
                });
                effects.go_on(job);
                None
            })
        };
        let cloud_job = Job::on(LaneName::Cloud, cloud_work).asked_in(window).within(&[]).if_lost(move |own, _, _| {
            own.finish_cloud_make(cloud_lost_makes.as_ref());
            own.end_press(Some(window), Some(&cloud_lost_press));
        });
        let Some(entry) = makes else { return Ok(self.submit(cloud_job)?) };
        let (acc, auto_id) = entry.clone();
        let (fail_press, pre_lost_press) = (press.clone(), press);
        let pre_write = AutomationJob {
            window: Some(window),
            press: None,
            change: Box::new(move |host, ids, clock| {
                host.in_ledger(ids, clock, |service, ctx| service.note_pending_cloud_schedule(acc, auto_id, ctx))
            }),
            settled: Box::new(move |own, effects, pre_result| {
                if let Err(error) = pre_result {
                    let failure = settled(own, Err(error.into()));
                    own.end_press(Some(window), Some(&fail_press));
                    return failure;
                }
                own.in_flight_cloud_makes.push(entry);
                effects.go_on(cloud_job);
                None
            }),
        };
        self.sync_automation_context();
        let pre_write = self.automation.job(pre_write, None).if_lost(move |own, _, effects| {
            own.end_press(Some(window), Some(&pre_lost_press));
            effects.look_again(AutomationEffect::ReadBack);
        });
        Ok(self.submit(pre_write)?)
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
            work: Box::new(move |desk| {
                desk.run(|jobs, plan, ctx| Ok(jobs.create_schedule(&id, &form, on, plan, ctx)))
                    .map_or_else(CloudOutcome::Failed, CloudOutcome::from)
            }),
            record: Box::new(move |kept, owner| {
                in_ledger_change(move |s, c| s.add_in_cloud(task, project, options, place_of(&kept, &owner), c))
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
            work: Box::new(move |desk| {
                desk.run(|jobs, plan, ctx| Ok(jobs.create_schedule(&moved, &form, on, plan, ctx)))
                    .map_or_else(CloudOutcome::Failed, CloudOutcome::from)
            }),
            record: Box::new(move |kept, owner| {
                in_ledger_change(move |s, c| s.move_task(&id, Some(place_of(&kept, &owner)), c))
            }),
            undo: |kept| Some(kept.id.clone()),
            settled: Arc::new(move |own, result| own.saved(window, ticket, result)),
        })
    }

    /// Has this computer start the automation `id` again, persisting the bring-home wish first and gathering
    /// any newly fired jobs without stopping them before ending the cloud schedule.
    pub(super) fn move_home(&mut self, window: WindowId, id: AutomationId, ticket: u64) -> Result<(), HostError> {
        let settled: Answered = Arc::new(move |own, result| own.saved(window, ticket, result));
        self.run_cloud_wish(window, Press::Save(ticket), CloudWish::BringHome(id), settled)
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
                CloudOutcome::from(
                    desk.run(|jobs, plan, ctx| jobs.change_schedule(&place.schedule, &form, timed_anew, plan, ctx)),
                )
            }),
            record: Box::new(move |kept, owner| {
                in_ledger_change(move |s, c| {
                    s.update_task(&id, edit, c)?;
                    s.move_task(&id, Some(place_of(&kept, &owner)), c)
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
            work: Box::new(move |desk| match &anew {
                Some(form) => {
                    match desk.run(|jobs, plan, ctx| Ok(jobs.create_schedule(&turned, form, on, plan, ctx))) {
                        Ok(ScheduleCreation::Made(kept)) => CloudOutcome::Done((kept, true)),
                        Ok(ScheduleCreation::CertainlyNotMade(err)) => CloudOutcome::CertainlyNotMade(err),
                        Ok(ScheduleCreation::Unclear(err)) | Err(err) => CloudOutcome::Failed(err),
                    }
                }
                None => CloudOutcome::from(desk.run(|jobs, plan, ctx| {
                    jobs.turn_schedule(&place.schedule, on, plan, ctx).map(|kept| (kept, false))
                })),
            }),
            record: Box::new(move |(kept, _), owner| {
                in_ledger_change(move |s, c| {
                    s.set_enabled(&id, enabled, c)?;
                    s.move_task(&id, Some(place_of(&kept, &owner)), c)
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
        if !self.own::<AutomationScope>().begins(window, &Press::PauseAll)? {
            return Ok(());
        }
        let begun = self.in_turn(window, Wish::Pause(paused));
        self.own::<AutomationScope>().has_begun(window, &Press::PauseAll, begun)
    }

    /// The same here and in the cloud, which switches all of its own or none. Those another account has there stay
    /// as they are, which is said. Persists the pause wish on disk first so nothing waiting starts while the cloud
    /// request is in flight, and takes the wish back if the cloud refuses.
    pub(super) fn pause_on_both_sides(&mut self, window: WindowId, paused: bool) -> Result<(), HostError> {
        let asker = self.account.signed_in();
        let (turns, elsewhere) = self
            .automations()
            .service()
            .map(|service| service.turns_in_cloud(paused, asker.as_ref()))
            .unwrap_or_default();
        if turns.is_empty() {
            let mut job = AutomationJob::pressed(window, Press::PauseAll, move |host, ids, clock| {
                host.set_paused(paused, ids, clock)
            });
            job.settled = Box::new(move |_, _, result| failure_of(result).or(elsewhere.map(of_another)));
            return self.automation_job(job);
        }
        let settled: Answered = Arc::new(|_, result| result.err());
        self.run_cloud_wish(window, Press::PauseAll, CloudWish::PauseAll(paused), settled)
    }

    pub(super) fn remove_automation(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        self.in_turn(window, Wish::Remove(id))
    }

    pub(super) fn remove_where_it_is(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        if self.cloud_place_now(&id)?.is_none() {
            return self.delete_automation(window, id);
        }
        let press = Press::Remove(id.clone());
        self.run_cloud_wish(window, press, CloudWish::Remove(id), Arc::new(|_, result| result.err()))
    }

    fn run_cloud_wish(
        &mut self,
        window: WindowId,
        press: Press,
        wish: CloudWish,
        settled: Answered,
    ) -> Result<(), HostError> {
        let epoch = self.automation.changes.asked_under(window, &press).unwrap_or(self.account.epoch());
        let desk = Arc::new(self.free_cloud_desk_of(epoch)?);
        let (asker, owner) = (self.account.signed_in(), self.cloud_owner());
        let slot: Arc<Mutex<Option<BeginCloudWish>>> = Arc::default();
        let pre_slot = Arc::clone(&slot);
        let release = |own: &mut Own<'_, AutomationScope>, w: &CloudWish| match w.task() {
            Some(id) => own.finish_task_wish(id),
            None => own.in_flight_pause = false,
        };
        let abort_in_ledger = |own: &mut Own<'_, AutomationScope>, effects: &mut Effects, w: CloudWish| {
            if matches!(w, CloudWish::PauseAll(_)) {
                save_unasked(own, effects, move |s, c| s.abort_cloud_wish(&w, c));
            }
        };
        let (pre_wish, cloud_wish, lost_wish) = (wish.clone(), wish.clone(), wish);
        let (fail_press, cloud_press, lost_press) = (press.clone(), press.clone(), press);
        let pre_write = AutomationJob {
            window: Some(window),
            press: None,
            change: in_ledger_change(move |s, ctx| {
                *pre_slot.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(s.begin_cloud_wish(pre_wish, owner, asker.as_ref(), ctx)?);
                Ok(())
            }),
            settled: Box::new(move |own, effects, pre_result| {
                if let Err(error) = pre_result {
                    let failure = settled(own, Err(error.into()));
                    own.end_press(Some(window), Some(&fail_press));
                    return failure;
                }
                let open_wish = match slot.lock().unwrap_or_else(PoisonError::into_inner).take() {
                    Some(BeginCloudWish::Open(open)) => *open,
                    Some(BeginCloudWish::Settled(done)) => {
                        if let Some(id) = &done.deleted {
                            own.left_by_all(id);
                        }
                        let failure = settled(own, Ok(())).or_else(|| done.elsewhere.map(of_another));
                        own.end_press(Some(window), Some(&fail_press));
                        return failure;
                    }
                    None => {
                        let failure = settled(own, Ok(()));
                        own.end_press(Some(window), Some(&fail_press));
                        return failure;
                    }
                };
                match cloud_wish.task() {
                    Some(id) => own.in_flight_task_wishes.push(id.clone()),
                    None => own.in_flight_pause = true,
                }
                let (lost_c_wish, lost_c_press) = (cloud_wish.clone(), cloud_press.clone());
                let cloud_settled = Arc::clone(&settled);
                let cloud_work = move || -> Settle<AutomationScope> {
                    let outcome = execute_open_wish(&desk, open_wish);
                    Box::new(move |own, _, effects| {
                        effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                        if !desk.is_current() {
                            release(own, &cloud_wish);
                            abort_in_ledger(own, effects, cloud_wish);
                            own.view.note_schedule_attempt(own.clock.as_ref(), epoch);
                            let failure = cloud_settled(own, Err(CloudError::StaleEpoch.into()));
                            own.end_press(Some(window), Some(&cloud_press));
                            return failure;
                        }
                        let (answer, cloud_err) = match outcome {
                            Ok(out) => out,
                            Err(err) => {
                                release(own, &cloud_wish);
                                own.view.note_schedule_attempt(own.clock.as_ref(), epoch);
                                let failure = cloud_settled(own, Err(refusal(err)));
                                own.end_press(Some(window), Some(&cloud_press));
                                return failure;
                            }
                        };
                        let res_slot: Arc<Mutex<SettledCloudWish>> = Arc::default();
                        let res_out = Arc::clone(&res_slot);
                        let (done_wish, lost_f_wish, lost_f_press) =
                            (cloud_wish.clone(), cloud_wish, cloud_press.clone());
                        let finish = AutomationJob {
                            window: Some(window),
                            press: Some(cloud_press),
                            change: in_ledger_change(move |s, c| {
                                *res_slot.lock().unwrap_or_else(PoisonError::into_inner) =
                                    s.settle_cloud_wish(answer, c)?;
                                Ok(())
                            }),
                            settled: Box::new(move |own, _, res| {
                                release(own, &done_wish);
                                own.view.note_schedule_attempt(own.clock.as_ref(), epoch);
                                let done = std::mem::take(&mut *res_out.lock().unwrap_or_else(PoisonError::into_inner));
                                if let Some(id) = &done.deleted {
                                    own.left_by_all(id);
                                }
                                let outcome = match (cloud_err, res) {
                                    (Some(err), _) => Err(refusal(err)),
                                    (None, Ok(())) => Ok(()),
                                    (None, Err(err)) => Err(err.into()),
                                };
                                cloud_settled(own, outcome).or_else(|| done.elsewhere.map(of_another))
                            }),
                        };
                        let finish = own.job(finish, None).if_lost(move |own, _, effects| {
                            release(own, &lost_f_wish);
                            abort_in_ledger(own, effects, lost_f_wish);
                            own.end_press(Some(window), Some(&lost_f_press));
                            effects.look_again(AutomationEffect::ReadBack);
                        });
                        effects.go_on(finish);
                        None
                    })
                };
                let cloud_job = Job::on(LaneName::Cloud, cloud_work).asked_in(Some(window)).within(&[]).if_lost(
                    move |own, _, effects| {
                        release(own, &lost_c_wish);
                        abort_in_ledger(own, effects, lost_c_wish);
                        own.end_press(Some(window), Some(&lost_c_press));
                    },
                );
                effects.go_on(cloud_job);
                None
            }),
        };
        self.sync_automation_context();
        let pre_write = self.automation.job(pre_write, None).if_lost(move |own, _, effects| {
            release(own, &lost_wish);
            own.end_press(Some(window), Some(&lost_press));
            effects.look_again(AutomationEffect::ReadBack);
        });
        Ok(self.submit(pre_write)?)
    }

    /// Reads now and then how the cloud keeps the automations and what it ran, including without a window
    /// whenever open wishes remain on disk. Returns whether it asked.
    pub(super) fn follow_cloud_schedules(&mut self) -> bool {
        let has_wishes = self.automations().service().is_some_and(AutomationService::has_open_cloud_wishes);
        if self.windows.ids().is_empty() && !has_wishes {
            return false;
        }
        if !self.start.account_known() {
            return has_wishes && self.look_who_is_signed_in();
        }
        if has_wishes && self.cloud.host().read().is_none() {
            self.restore_cloud();
            return true;
        }
        let (view, now) = (self.automations(), self.kernel.clock.now_utc());
        let (Some(service), Some(owner)) = (view.service(), self.cloud_owner()) else { return false };
        let in_flight = InFlightCloudWishes {
            makes: &self.automation.in_flight_cloud_makes,
            tasks: &self.automation.in_flight_task_wishes,
            pause: self.automation.in_flight_pause,
        };
        let Some(on_record) = service.cloud_ledger_record(owner, now, in_flight) else {
            return false;
        };
        let pause = if self.windows.on_page(Surface::Automations).is_empty() { LOOK_SELDOM } else { LOOK_EVERY };
        let Some(turn) = view.take_schedule_look(self.kernel.clock.as_ref(), self.account.epoch(), pause) else {
            return false;
        };
        let Ok(desk) = self.free_cloud_desk() else { return false };
        let work = move || -> Settle<AutomationScope> {
            let update = look(&desk, &on_record);
            let account = on_record.owner.account;
            Box::new(move |own, standing, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                let update = update.ok().filter(|_| standing.is_current())?;
                let deleted_ids: Arc<Mutex<Vec<AutomationId>>> = Arc::default();
                let deleted_out = Arc::clone(&deleted_ids);
                let mut job = AutomationJob::unasked(move |host, ids, clock| {
                    host.in_ledger(ids, clock, |s, c| {
                        let deleted = s.apply_cloud_look(&account, update, c)?;
                        *deleted_ids.lock().unwrap_or_else(PoisonError::into_inner) = deleted;
                        Ok(())
                    })
                });
                job.settled = Box::new(move |own, _, _| {
                    for id in deleted_out.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
                        own.left_by_all(&id);
                    }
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
