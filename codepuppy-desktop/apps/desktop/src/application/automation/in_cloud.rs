//! Automations the cloud starts, also while this computer is off. The cloud is asked first and the ledger
//! follows what it said; what the ledger then cannot hold is taken back in the cloud. What ran there is read
//! while the application is open, and the files it made are saved in the project.

use std::path::Path;

use codepuppy_automation::{
    AutomationContext, AutomationService, AutomationTask, BeginCloudWish, CloudCreateReply, CloudJobState,
    CloudLedgerRecord, CloudLookUpdate, CloudOwner, CloudPass, CloudPlace, CloudRun, CloudRunTarget, CloudScheduleSpec,
    CloudTurn, CloudWish, CloudWishAnswer, CreatedOrphan, DomainError as LedgerError, InFlightWishTag, OpenCloudWish,
    OpenCloudWishAction, OrphanRemaining, SettledCloudWish, TaskEdit, TaskOptions,
};
use codepuppy_cloud::schedules::{
    KeptSchedule, OrphanProgress, OrphanSchedule, PassedOver, ScheduleCreation, ScheduleForm,
};
use codepuppy_cloud::{CloudFailure, DomainError as CloudError};
use codepuppy_contracts::entities::{AutomationId, CloudJobId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_extensions::encoding::format_iso_utc;
use codepuppy_platform::network::cloud::output::ProjectFolder;
use codepuppy_platform::network::cloud::runs::RunFolder;

use super::changes::Wish;
use super::*;
use crate::application::cloud::runs::{SavedFiles, save_answer, save_listed};
use crate::bindings::account::account_name;
use crate::bindings::automation::cloud_schedule_refusal as refusal;

type Said<T> = Result<T, CloudError>;
type Answered = Arc<dyn Fn(&mut Own<'_, AutomationScope>, Result<(), HostError>) -> Option<HostError> + Send + Sync>;

fn of_another(name: String) -> HostError {
    AutomationError::Domain(LedgerError::OfAnotherAccount(name)).into()
}

fn finish_press(
    own: &mut Own<'_, AutomationScope>,
    window: WindowId,
    press: &Press,
    settled: &Answered,
    res: Result<(), HostError>,
) -> Option<HostError> {
    let failure = settled(own, res);
    own.end_press(Some(window), Some(press));
    failure
}

fn cloud_owner(account: &AccountScope) -> Option<CloudOwner> {
    let snapshot = account.service()?.snapshot();
    let acc = snapshot.account.clone()?;
    let name = account_name(&snapshot).or_else(|| Some(snapshot.summary.as_ref()?.display_name.trim().to_owned()));
    let name = name.filter(|name| !name.is_empty()).unwrap_or_else(|| acc.as_str().to_owned());
    Some(CloudOwner { account: acc, name })
}

fn place_of(kept: &KeptSchedule, owner: &CloudOwner) -> CloudPlace {
    CloudPlace::of_remote(kept.id.clone(), owner.clone(), kept.enabled, kept.next_fire_at, kept.stopped_by.clone())
}

fn schedule_form(spec: &CloudScheduleSpec) -> ScheduleForm {
    ScheduleForm::for_task(&spec.name, spec.cron.clone(), &spec.prompt)
}

fn orphan_remaining(progress: OrphanProgress) -> OrphanRemaining {
    match progress {
        OrphanProgress::Gone => None,
        OrphanProgress::Remaining { schedule, jobs } => Some((schedule, jobs)),
    }
}

fn query_and_save_run(desk: &CloudDesk, run: CloudRun) -> CloudRun {
    let said = desk.run(|jobs, plan, ctx| jobs.query(&run.job, plan, ctx));
    let queried = match &said {
        Ok(status) => Ok(linked(status).state),
        Err(CloudError::Refused(CloudFailure::NotFound)) => Err(true),
        Err(_) => Err(false),
    };
    let run = run.with_queried_state(queried);
    if run.state == CloudJobState::Completed {
        save_made(desk, run, said.ok().and_then(|status| status.document()))
    } else {
        run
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

    let mut has_deferred_wishes = false;
    let mut removed_wishes = Vec::new();
    for (automation, sid, jobs) in on_record.removal_wishes() {
        if on_record.has_unrecorded_runs(&sid, &fired_triples) {
            has_deferred_wishes = true;
            continue;
        }
        let progress =
            reconcile(OrphanSchedule { automation: automation.clone(), schedule: Some(sid.clone()), jobs }, &kept);
        if progress == OrphanProgress::Gone {
            kept.retain(|k| k.id != sid);
        }
        removed_wishes.push((automation, orphan_remaining(progress)));
    }
    let mut brought_home = Vec::new();
    for (automation, sid) in on_record.bring_home_wishes() {
        if on_record.has_unrecorded_runs(&sid, &fired_triples) {
            has_deferred_wishes = true;
            continue;
        }
        if desk.run(|j, p, c| j.end_schedule(&sid, p, c)).is_ok() {
            kept.retain(|k| k.id != sid);
            brought_home.push(automation);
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
        CloudLedgerRecord::classify_pause_outcome(want, res.map_err(|e| matches!(e, CloudError::Refused(_))))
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
    Ok(CloudLookUpdate {
        places,
        orphans,
        removed_wishes,
        brought_home,
        pause_settled,
        passes,
        runs,
        has_deferred_wishes,
    })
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
    effects.go_on(own.job(AutomationJob::unasked(in_ledger_change(act)), None).within(&[]));
}

fn execute_open_wish(desk: &CloudDesk, wish: OpenCloudWish) -> Said<(CloudWishAnswer, Option<CloudError>)> {
    let OpenCloudWish { owner, elsewhere, action } = wish;
    match action {
        OpenCloudWishAction::CreateSchedule { id, spec, on, purpose } => {
            let form = schedule_form(&spec);
            let (reply, err) = match desk.run(|jobs, plan, ctx| Ok(jobs.create_schedule(&id, &form, on, plan, ctx))) {
                Ok(ScheduleCreation::Made(kept)) => (CloudCreateReply::Made(Box::new(place_of(&kept, &owner))), None),
                Ok(ScheduleCreation::CertainlyNotMade(err)) => (CloudCreateReply::CertainlyNotMade, Some(err)),
                Ok(ScheduleCreation::Unclear(err)) | Err(err) => (CloudCreateReply::Unclear, Some(err)),
            };
            Ok((CloudWishAnswer::Created { account: owner.account, id, purpose, reply }, err))
        }
        OpenCloudWishAction::ChangeSchedule { id, schedule, spec, edit } => {
            let form = schedule_form(&spec);
            let kept =
                desk.run(|jobs, plan, ctx| jobs.change_schedule(&schedule, &form, spec.timed_anew, plan, ctx))?;
            Ok((CloudWishAnswer::Changed { id, edit, place: Box::new(place_of(&kept, &owner)) }, None))
        }
        OpenCloudWishAction::TurnSchedule { id, schedule, on, enabled } => {
            let kept = desk.run(|jobs, plan, ctx| jobs.turn_schedule(&schedule, on, plan, ctx))?;
            Ok((CloudWishAnswer::Turned { id, enabled, place: Box::new(place_of(&kept, &owner)) }, None))
        }
        OpenCloudWishAction::PauseAll { paused, turns } => {
            let pairs: Vec<_> = turns.into_iter().map(|CloudTurn { id, schedule, on }| (id, schedule, on)).collect();
            let (stand, turned) =
                desk.run(|j, p, c| Ok(j.turn_schedules(&pairs, p, c))).unwrap_or_else(|e| (Vec::new(), Err(e)));
            let places = stand.into_iter().map(|(id, kept)| (id, place_of(&kept, &owner))).collect();
            let settled = CloudLedgerRecord::classify_pause_outcome(
                paused,
                turned.as_ref().copied().map_err(|e| matches!(e, CloudError::Refused(_))),
            );
            Ok((CloudWishAnswer::PauseAll { paused, places, settled, elsewhere }, turned.err()))
        }
        OpenCloudWishAction::Remove(snap) => {
            let (kept, fired) =
                (desk.run(|j, p, c| j.schedules(p, c))?, desk.run(|j, p, c| j.fired_jobs(snap.since, p, c))?);
            let triples: Vec<_> = fired.iter().map(|f| (f.schedule.clone(), f.job.clone(), f.at)).collect();
            let newly_discovered = !snap.newly_fired(&triples).is_empty();
            let runs: Vec<CloudRun> =
                snap.open_and_fired(&triples).into_iter().map(|r| query_and_save_run(desk, r)).collect();
            if newly_discovered && !snap.place.is_gone() {
                return Ok((snap.persist_runs_answer(owner, elsewhere, runs, true), None));
            }
            let schedule = (!snap.place.is_gone()).then(|| snap.place.schedule.clone());
            let orphan = OrphanSchedule { automation: snap.id.clone(), schedule, jobs: snap.remove_jobs() };
            let progress = desk.run(|j, p, c| Ok(j.reconcile_orphan(&orphan, &kept, &fired, p, c)))?;
            Ok((CloudWishAnswer::Remove { id: snap.id, remaining: orphan_remaining(progress), runs }, None))
        }
        OpenCloudWishAction::BringHome(snap) => {
            let fired = desk.run(|jobs, plan, c| jobs.fired_jobs(snap.since, plan, c))?;
            let triples: Vec<_> = fired.into_iter().map(|f| (f.schedule, f.job, f.at)).collect();
            let runs: Vec<CloudRun> =
                snap.newly_fired(&triples).into_iter().map(|r| query_and_save_run(desk, r)).collect();
            if !runs.is_empty() {
                return Ok((snap.persist_runs_answer(owner, elsewhere, runs, false), None));
            }
            desk.run(|jobs, plan, c| jobs.end_schedule(&snap.place.schedule, plan, c))?;
            Ok((CloudWishAnswer::BringHome { id: snap.id, runs: Vec::new() }, None))
        }
    }
}

fn reconcile_orphan_now(effects: &mut Effects, desk: Arc<CloudDesk>, orphan: CreatedOrphan) {
    let _ = CloudDesk::take_back;
    if !desk.is_current() {
        return;
    }
    let CreatedOrphan { account, automation, schedule } = orphan;
    let (saved, since) = (schedule.clone(), UtcTimestamp::from_epoch_millis(0));
    let target = OrphanSchedule { automation, schedule: Some(schedule), jobs: Vec::new() };
    let job = Job::on(LaneName::Cloud, move || -> Settle<AutomationScope> {
        let progress =
            desk.is_current().then(|| desk.run(|j, p, c| Ok(j.reconcile_orphan_live(&target, since, p, c))).ok());
        Box::new(move |own, _, effects| {
            effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
            let rem = progress.flatten().map_or_else(|| Some((Some(saved), Vec::new())), orphan_remaining);
            let auto_id = target.automation;
            save_unasked(own, effects, move |s, c| s.apply_orphan_outcome(&account, &auto_id, rem, c));
            None
        })
    });
    effects.go_on(job.within(&[]));
}

fn release_superseded_wish(
    own: &mut Own<'_, AutomationScope>,
    effects: &mut Effects,
    tag: &InFlightWishTag,
    orphan: Option<CreatedOrphan>,
) {
    own.in_flight_wishes.release(tag);
    if let Some(CreatedOrphan { account, automation, schedule }) = orphan {
        save_unasked(own, effects, move |s, c| {
            s.update_pending_cloud_schedule(&account, &automation, Some(schedule), Vec::new(), c)
        });
    }
    if let Some(want) = tag.pause_want {
        save_unasked(own, effects, move |s, c| s.finish_pause_wish(want, false, c));
    }
}

fn dispatch_open_wish(
    desk: Arc<CloudDesk>,
    epoch: AccountEpoch,
    window: WindowId,
    press: Press,
    open_wish: OpenCloudWish,
    settled: Answered,
) -> Job<AutomationScope> {
    let tag = open_wish.in_flight_tag();
    let (lost_tag, lost_press) = (tag.clone(), press.clone());
    let cloud_work = move || -> Settle<AutomationScope> {
        let outcome = execute_open_wish(&desk, open_wish);
        Box::new(move |own, _, effects| {
            effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
            let finish_attempt = move |own: &mut Own<'_, AutomationScope>, tag: &InFlightWishTag| {
                own.in_flight_wishes.release(tag);
                if tag.counts_as_look {
                    own.view.note_schedule_attempt(own.clock.as_ref(), epoch);
                }
            };
            let (answer, cloud_err) = match outcome {
                Ok(out) => out,
                Err(err) => {
                    finish_attempt(own, &tag);
                    let err = if desk.is_current() { refusal(err) } else { CloudError::StaleEpoch.into() };
                    return finish_press(own, window, &press, &settled, Err(err));
                }
            };
            let lost_orphan = answer.created_orphan();
            if !desk.is_current() {
                if tag.counts_as_look {
                    own.view.note_schedule_attempt(own.clock.as_ref(), epoch);
                }
                release_superseded_wish(own, effects, &tag, lost_orphan);
                return finish_press(own, window, &press, &settled, Err(CloudError::StaleEpoch.into()));
            }
            let res_slot: Arc<Mutex<(SettledCloudWish, Option<CreatedOrphan>)>> = Arc::default();
            let res_out = Arc::clone(&res_slot);
            let (done_tag, lost_f_tag, owner_account) = (tag.clone(), tag.clone(), tag.owner_account);
            let (desk_in_change, unwritten_desk, lost_desk) = (Arc::clone(&desk), Arc::clone(&desk), Arc::clone(&desk));
            let (says_lost, done_press, lost_f_press) = (Arc::clone(&settled), press.clone(), press);
            let finish = AutomationJob {
                window: Some(window),
                press: None,
                change: in_ledger_change(move |s, c| {
                    let is_current = desk_in_change.is_current() && c.unattended.current_account() == owner_account;
                    let (settled_res, orphan) = s.settle_cloud_wish(answer, is_current, c);
                    let (done, res) = match settled_res {
                        Ok(done) => (done, Ok(())),
                        Err(err) => (SettledCloudWish::default(), Err(err)),
                    };
                    *res_slot.lock().unwrap_or_else(PoisonError::into_inner) = (done, orphan);
                    res
                }),
                settled: Box::new(move |own, effects, res| {
                    let (done, orphan) = std::mem::take(&mut *res_out.lock().unwrap_or_else(PoisonError::into_inner));
                    if res.is_ok()
                        && !done.stale_epoch
                        && let Some(next_open) = done.continue_with
                    {
                        effects.go_on(dispatch_open_wish(
                            unwritten_desk,
                            epoch,
                            window,
                            done_press,
                            *next_open,
                            settled,
                        ));
                        return None;
                    }
                    finish_attempt(own, &done_tag);
                    let current_at_end = unwritten_desk.is_current();
                    if let Some(orphan) = orphan {
                        reconcile_orphan_now(effects, unwritten_desk, orphan);
                    }
                    if let Some(id) = &done.deleted {
                        own.left_by_all(id);
                    }
                    let outcome = if done.stale_epoch {
                        Err(CloudError::StaleEpoch.into())
                    } else if let Some(err) = cloud_err {
                        Err(if current_at_end { refusal(err) } else { CloudError::StaleEpoch.into() })
                    } else {
                        res.map_err(HostError::from)
                    };
                    finish_press(own, window, &done_press, &settled, outcome).or_else(|| done.elsewhere.map(of_another))
                }),
            };
            let finish = own.job(finish, None).within(&[Scope::Account]).for_its_account().if_lost(
                move |own, standing, effects| {
                    if !standing.is_current() || !lost_desk.is_current() {
                        release_superseded_wish(own, effects, &lost_f_tag, lost_orphan);
                        says_lost(own, Err(CloudError::StaleEpoch.into()));
                    } else {
                        own.in_flight_wishes.release(&lost_f_tag);
                        if let Some(orphan) = lost_orphan {
                            reconcile_orphan_now(effects, lost_desk, orphan);
                        }
                    }
                    own.end_press(Some(window), Some(&lost_f_press));
                    effects.look_again(AutomationEffect::ReadBack);
                },
            );
            effects.go_on(finish);
            None
        })
    };
    Job::on(LaneName::Cloud, cloud_work).asked_in(Some(window)).within(&[]).if_lost(move |own, _, _| {
        own.in_flight_wishes.release(&lost_tag);
        own.end_press(Some(window), Some(&lost_press));
    })
}

impl HostCore {
    /// Where the cloud keeps the automation `id`, which it is asked to change now.
    pub(super) fn cloud_place_now(&self, id: &AutomationId) -> Result<Option<CloudPlace>, HostError> {
        let Some(service) = self.automations().service() else { return Ok(None) };
        let place = service.cloud_place_for(id, self.account.signed_in().as_ref());
        Ok(place.map_err(AutomationError::Domain)?.cloned())
    }

    /// Makes `task` in the cloud, and then here.
    pub(super) fn make_in_cloud(
        &mut self,
        window: WindowId,
        task: AutomationTask,
        project: Option<CanonicalDirectory>,
        options: TaskOptions,
    ) -> Result<(), HostError> {
        let made = task.id.clone();
        let wish = CloudWish::Make { task: Box::new(task), project, options };
        let settled: Answered = Arc::new(move |own, result| own.made(window, made.clone(), result));
        self.run_cloud_wish(window, Press::Make, wish, settled)
    }

    /// Has the cloud start the automation `id` from now on.
    pub(super) fn move_to_cloud(&mut self, window: WindowId, id: AutomationId, ticket: u64) -> Result<(), HostError> {
        let settled: Answered = Arc::new(move |own, result| own.saved(window, ticket, result));
        self.run_cloud_wish(window, Press::Save(ticket), CloudWish::MoveToCloud(id), settled)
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
        let wish = CloudWish::Change { id, schedule: place.schedule, edit: Box::new(edit) };
        let settled: Answered = Arc::new(move |own, result| own.saved(window, ticket, result));
        self.run_cloud_wish(window, Press::Save(ticket), wish, settled)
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
        self.run_cloud_wish(window, press, CloudWish::Turn { id, enabled }, Arc::new(|_, r| r.err()))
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
    /// request is in flight, and takes the wish back only if the cloud definitely refuses.
    pub(super) fn pause_on_both_sides(&mut self, window: WindowId, paused: bool) -> Result<(), HostError> {
        self.run_cloud_wish(window, Press::PauseAll, CloudWish::PauseAll(paused), Arc::new(|_, r| r.err()))
    }

    pub(super) fn remove_automation(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
        self.in_turn(window, Wish::Remove(id))
    }

    pub(super) fn remove_where_it_is(&mut self, window: WindowId, id: AutomationId) -> Result<(), HostError> {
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
        let desk = match self.free_cloud_desk_of(epoch) {
            Ok(desk) => Ok(Arc::new(desk)),
            Err(err @ HostError::Cloud(CloudError::StaleEpoch)) => return Err(err),
            Err(err) => Err(err),
        };
        let asker = self.account.signed_in();
        let owner = desk.is_ok().then(|| cloud_owner(&self.account)).flatten();
        let slot: Arc<Mutex<Option<BeginCloudWish>>> = Arc::default();
        let pre_slot = Arc::clone(&slot);
        let (fail_press, cloud_press, lost_press) = (press.clone(), press.clone(), press);
        let pre_write = AutomationJob {
            window: Some(window),
            press: None,
            change: in_ledger_change(move |s, ctx| {
                *pre_slot.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(s.begin_cloud_wish(wish, owner, asker.as_ref(), ctx)?);
                Ok(())
            }),
            settled: Box::new(move |own, effects, pre_result| {
                if let Err(error) = pre_result {
                    let err = match (error, desk) {
                        (AutomationError::Domain(LedgerError::InvalidState), Err(desk_err)) => desk_err,
                        (other, _) => other.into(),
                    };
                    return finish_press(own, window, &fail_press, &settled, Err(err));
                }
                let open_wish = match slot.lock().unwrap_or_else(PoisonError::into_inner).take() {
                    Some(BeginCloudWish::Open(open)) => *open,
                    Some(BeginCloudWish::UnsupportedCloudInterval) => {
                        let err = HostError::OperationRefused(Message::AutomationCloudInterval);
                        return finish_press(own, window, &fail_press, &settled, Err(err));
                    }
                    Some(BeginCloudWish::Settled(done)) => {
                        if let Some(id) = &done.deleted {
                            own.left_by_all(id);
                        }
                        return finish_press(own, window, &fail_press, &settled, Ok(()))
                            .or_else(|| done.elsewhere.map(of_another));
                    }
                    None => return finish_press(own, window, &fail_press, &settled, Ok(())),
                };
                let desk = match desk {
                    Ok(desk) => desk,
                    Err(err) => return finish_press(own, window, &fail_press, &settled, Err(err)),
                };
                let _ = own.in_flight_wishes.acquire(&open_wish);
                effects.go_on(dispatch_open_wish(desk, epoch, window, cloud_press, open_wish, settled));
                None
            }),
        };
        self.sync_automation_context();
        let pre_write = self.automation.job(pre_write, None).within(&[Scope::Account]).for_its_account().if_lost(
            move |own, _, effects| {
                own.end_press(Some(window), Some(&lost_press));
                effects.look_again(AutomationEffect::ReadBack);
            },
        );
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
        let (Some(service), Some(owner)) = (view.service(), cloud_owner(&self.account)) else { return false };
        let Some(on_record) = service.cloud_ledger_record(owner, now, self.automation.in_flight_wishes.as_ref()) else {
            return false;
        };
        let on_page = !self.windows.on_page(Surface::Automations).is_empty();
        let Some(turn) = view.take_schedule_look(self.kernel.clock.as_ref(), self.account.epoch(), on_page) else {
            return false;
        };
        let Ok(desk) = self.free_cloud_desk() else { return false };
        let work = move || -> Settle<AutomationScope> {
            let update = look(&desk, &on_record);
            let account = on_record.owner.account;
            Box::new(move |own, standing, effects| {
                effects.look_again(AccountEffect::CredentialsUsed(desk.credentials()));
                let update = update.ok().filter(|_| standing.is_current() && desk.is_current())?;
                let needs_follow_up = update.has_deferred_wishes;
                let deleted_ids: Arc<Mutex<Vec<AutomationId>>> = Arc::default();
                let deleted_out = Arc::clone(&deleted_ids);
                let turn_guard = Arc::new(turn);
                let lost_turn = Arc::clone(&turn_guard);
                let job = AutomationJob {
                    window: None,
                    press: None,
                    change: in_ledger_change(move |s, c| {
                        if desk.is_current() && c.unattended.current_account().as_ref() == Some(&account) {
                            *deleted_ids.lock().unwrap_or_else(PoisonError::into_inner) =
                                s.apply_cloud_look(&account, update, c)?;
                        }
                        Ok(())
                    }),
                    settled: Box::new(move |own, effects, res| {
                        for id in deleted_out.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
                            own.left_by_all(&id);
                        }
                        drop(turn_guard);
                        if res.is_ok() && needs_follow_up {
                            own.view.look_at_schedules_now();
                            effects.look_again(AutomationEffect::FollowCloudSchedules);
                        }
                        None
                    }),
                };
                let apply = own.job(job, None).within(&[Scope::Account]).for_its_account().if_lost(move |_, _, _| {
                    drop(lost_turn);
                });
                effects.go_on(apply);
                None
            })
        };
        self.submit(Job::on(LaneName::Cloud, work).within(&[Scope::Account])).is_ok()
    }

    /// Asks the cloud now for the files of the run `job` it did not hand over before. A look that is on its way
    /// does that. Only the account it ran for has them.
    pub(super) fn fetch_cloud_files(&mut self, job: &CloudJobId) -> Result<(), HostError> {
        if let Some(service) = self.automations().service() {
            service.cloud_run_for(job, self.account.signed_in().as_ref()).map_err(AutomationError::Domain)?;
            self.automations().look_at_schedules_now();
            self.follow_cloud_schedules();
        }
        Ok(())
    }

    /// Shows what the run `job` of the cloud found out, or else its first file, in the project that was saved in.
    pub(super) fn open_cloud_files(&mut self, window: WindowId, job: &CloudJobId) -> Result<(), HostError> {
        let service = self.automations().service().ok_or(AutomationError::Domain(LedgerError::NoReport))?;
        match service.cloud_run_target(job).map_err(AutomationError::Domain)? {
            CloudRunTarget::Answer { automation, report, text } => {
                if self.automation.report(&report).is_none() {
                    self.own::<AutomationScope>().keep_report(window, automation, report.clone(), text);
                } else {
                    self.own::<AutomationScope>().attach_report(window, &report);
                }
                self.show_report(window, report)
            }
            CloudRunTarget::ProjectFile { project, file } => {
                self.show_file_of(window, project, file);
                Ok(())
            }
        }
    }
}
