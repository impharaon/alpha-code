//! Automations the cloud starts, also while this computer is off. The cloud is asked first and the ledger
//! follows what it said; what the ledger then cannot hold is taken back in the cloud. What ran there is read
//! while the application is open, and the files it made are saved in the project.

use std::path::Path;
use std::time::Duration;

use codepuppy_automation::{
    AutomationContext, AutomationService, AutomationTask, CloudAnswer, CloudJobState, CloudLedgerRecord, CloudOwner,
    CloudPass, CloudPlace, CloudRun, CloudTurn, DomainError as LedgerError, OrphanRemaining, ScheduleSpec, TaskEdit,
    TaskOptions, cloud_cron,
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

/// What the cloud says about its schedules and the runs it made.
struct News {
    kept: Vec<KeptSchedule>,
    runs: Vec<CloudRun>,
    passes: Vec<(AutomationId, Vec<CloudPass>)>,
    orphans: Vec<(AutomationId, OrphanRemaining)>,
}

/// Reads the schedules and what ran since `on_record.since`, saves files of runs that ended, and reconciles
/// only this machine's own `orphans` via `codepuppy-cloud`. Other machines' schedules and jobs are left alone.
fn look(desk: &CloudDesk, on_record: &CloudLedgerRecord) -> Said<News> {
    let kept = desk.run(|jobs, plan, ctx| jobs.schedules(plan, ctx))?;
    let fired = desk.run(|jobs, plan, ctx| jobs.fired_jobs(on_record.since, plan, ctx))?;
    let fired_triples: Vec<_> = fired.iter().map(|f| (f.schedule.clone(), f.job.clone(), f.at)).collect();
    let open_runs =
        on_record.open_runs_with_fired(&fired_triples, |sid, auto| kept.iter().any(|k| &k.id == sid && k.is_of(auto)));
    let orphans = on_record
        .active_orphans(|auto, tasks| kept.iter().any(|k| tasks.contains_key(&k.id) && k.is_of(auto)))
        .into_iter()
        .map(|o| {
            let orphan =
                OrphanSchedule { automation: o.automation.clone(), schedule: o.schedule.clone(), jobs: o.jobs.clone() };
            let progress = desk
                .run(|jobs, plan, ctx| Ok(jobs.reconcile_orphan(&orphan, &kept, &fired, plan, ctx)))
                .unwrap_or(OrphanProgress::Remaining { schedule: orphan.schedule, jobs: orphan.jobs });
            (o.automation.clone(), orphan_remaining(progress))
        })
        .collect();

    let mut runs = Vec::new();
    for run in open_runs {
        let said = desk.run(|jobs, plan, ctx| jobs.query(&run.job, plan, ctx));
        let state = match &said {
            _ if run.state.is_terminal() => run.state,
            Ok(status) => linked(status).state,
            Err(CloudError::Refused(CloudFailure::NotFound)) => CloudJobState::Failed,
            Err(_) => run.state,
        };
        runs.push(if state == CloudJobState::Completed {
            save_made(desk, run, said.ok().and_then(|status| status.document()))
        } else {
            CloudRun { state, ..run }
        });
    }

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
    Ok(News { kept, runs, passes, orphans })
}

/// Saves what `run` `says` and the files it made in its project. What the cloud does not hand over now, or what
/// cannot be written while the local project folder is unopenable, is waited for and tried again.
fn save_made(desk: &CloudDesk, run: CloudRun, says: Option<String>) -> CloudRun {
    let project = run.project.as_ref().and_then(|project| ProjectFolder::open(Path::new(project.as_str())).ok());
    let now = format_iso_utc(desk.clock.now_utc());
    let mut folder = project.and_then(|project| RunFolder::open(project, run.job.as_str(), now).ok());
    let answer_text = says.or_else(|| run.answer.as_ref().and_then(|answer| answer.text.clone()));
    let saved = save_answer(desk, folder.as_mut(), answer_text.as_deref());
    let answer = answer_text.and_then(|says| CloudAnswer::new(says, saved.is_some())).or(run.answer);
    let run = CloudRun { state: CloudJobState::Completed, answer, files: saved.into_iter().collect(), ..run };
    let listed = match desk.run(|jobs, plan, ctx| jobs.made(&run.job, plan, ctx)) {
        Ok(listed) => listed,
        // Lost is only what the cloud no longer has.
        Err(CloudError::Refused(CloudFailure::NotFound)) => {
            let missing = run.missing.saturating_add(run.pending_files);
            return CloudRun { missing, pending_files: 0, awaits_files: false, awaits_folder: false, ..run };
        }
        Err(_) => return CloudRun { awaits_files: true, awaits_folder: false, ..run },
    };
    if run.project.is_none() {
        let missing = listed.len() as u32;
        return CloudRun { missing, pending_files: 0, awaits_files: false, awaits_folder: false, ..run };
    }
    let SavedFiles { paths, missing, awaits, local_blocked } = save_listed(desk, folder.as_mut(), &listed);
    let pending_files = if awaits { (listed.len() as u32).saturating_sub(paths.len() as u32 + missing) } else { 0 };
    CloudRun {
        files: run.files.into_iter().chain(paths).collect(),
        missing,
        pending_files,
        awaits_files: awaits,
        awaits_folder: awaits && local_blocked,
        ..run
    }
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

fn save_unasked(
    own: &Own<'_, AutomationScope>,
    effects: &mut Effects,
    act: impl FnOnce(&mut AutomationService, &AutomationContext<'_>) -> Result<(), LedgerError> + Send + 'static,
) {
    let job = AutomationJob::unasked(move |host, ids, clock| host.in_ledger(ids, clock, act));
    effects.go_on(own.job(job, None));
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
            work: Box::new(move |desk| {
                desk.run(|jobs, plan, ctx| Ok(jobs.create_schedule(&moved, &form, on, plan, ctx)))
                    .map_or_else(CloudOutcome::Failed, CloudOutcome::from)
            }),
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
            work: Box::new(move |desk| {
                CloudOutcome::from(desk.run(|jobs, plan, ctx| jobs.end_schedule(&place.schedule, plan, ctx)))
            }),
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
                CloudOutcome::from(
                    desk.run(|jobs, plan, ctx| jobs.change_schedule(&place.schedule, &form, timed_anew, plan, ctx)),
                )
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
        let epoch = self.automation.changes.asked_under(window, &Press::PauseAll).unwrap_or(self.account.epoch());
        let desk = Arc::new(self.free_cloud_desk_of(epoch)?);
        let owner = self.cloud_owner();
        let pairs: Vec<_> = turns.into_iter().map(|CloudTurn { id, schedule, on }| (id, schedule, on)).collect();
        let rollback = move |own: &mut Own<'_, AutomationScope>, effects: &mut Effects| {
            save_unasked(own, effects, move |s, c| s.finish_pause_wish(paused, false, c));
            own.end_press(Some(window), Some(&Press::PauseAll));
        };
        let pre_write = AutomationJob {
            window: Some(window),
            press: None,
            change: Box::new(move |host, ids, clock| host.in_ledger(ids, clock, |s, c| s.begin_pause_wish(paused, c))),
            settled: Box::new(move |own, effects, pre_result| {
                if let Err(error) = pre_result {
                    own.end_press(Some(window), Some(&Press::PauseAll));
                    return Some(error.into());
                }
                let cloud_work = move || -> Settle<AutomationScope> {
                    let (stand, turned) = desk
                        .run(|jobs, plan, ctx| Ok(jobs.turn_schedules(&pairs, plan, ctx)))
                        .unwrap_or_else(|e| (Vec::new(), Err(e)));
                    Box::new(move |own, _, effects| {
                        effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                        let is_current = desk.is_current();
                        let err = if is_current { turned.err() } else { Some(CloudError::StaleEpoch) };
                        let ok = err.is_none();
                        let finish = AutomationJob {
                            window: Some(window),
                            press: Some(Press::PauseAll),
                            change: Box::new(move |host, ids, clock| {
                                host.in_ledger(ids, clock, |s, c| {
                                    if is_current && let Some(owner) = &owner {
                                        for (id, kept) in stand {
                                            s.move_task(&id, Some(place_of(&kept, owner)), c)?;
                                        }
                                    }
                                    s.finish_pause_wish(paused, ok, c)
                                })
                            }),
                            settled: Box::new(move |_, _, res| {
                                err.map(refusal).or_else(|| failure_of(res)).or_else(|| elsewhere.map(of_another))
                            }),
                        };
                        let finish = own.job(finish, None).if_lost(move |own, _, effects| {
                            rollback(own, effects);
                            effects.look_again(AutomationEffect::ReadBack);
                        });
                        effects.go_on(finish);
                        None
                    })
                };
                let cloud_job = Job::on(LaneName::Cloud, cloud_work)
                    .asked_in(Some(window))
                    .within(&[])
                    .if_lost(move |own, _, effects| rollback(own, effects));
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
            work: Box::new(move |desk| {
                CloudOutcome::from(desk.run(|jobs, plan, ctx| jobs.end_schedule(&place.schedule, plan, ctx)))
            }),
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

    /// Reads now and then how the cloud keeps the automations and what it ran. Returns whether it asked.
    pub(super) fn follow_cloud_schedules(&mut self) -> bool {
        if self.windows.ids().is_empty() || !self.start.account_known() {
            return false;
        }
        let (view, now) = (self.automations(), self.kernel.clock.now_utc());
        let (Some(service), Some(owner)) = (view.service(), self.cloud_owner()) else { return false };
        let Some(on_record) = service.cloud_ledger_record(owner, now, &self.automation.in_flight_cloud_makes) else {
            return false;
        };
        let pause = if self.windows.on_page(Surface::Automations).is_empty() { LOOK_SELDOM } else { LOOK_EVERY };
        let Some(turn) = view.take_schedule_look(self.kernel.clock.as_ref(), self.account.epoch(), pause) else {
            return false;
        };
        let Ok(desk) = self.free_cloud_desk() else { return false };
        let work = move || -> Settle<AutomationScope> {
            let news = look(&desk, &on_record);
            let owner = on_record.owner;
            Box::new(move |own, standing, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                let News { kept, runs, passes, orphans } = news.ok().filter(|_| standing.is_current())?;
                let places: Vec<_> = kept.iter().map(|kept| place_of(kept, &owner)).collect();
                let mut job = AutomationJob::unasked(move |host, ids, clock| {
                    host.in_ledger(ids, clock, |s, c| {
                        s.apply_cloud_look(&owner.account, &places, orphans, passes, runs, c)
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
