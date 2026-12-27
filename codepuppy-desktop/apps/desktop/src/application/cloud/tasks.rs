//! The forms that start a task in the cloud: what a window filled in, the folder it chose for the results and
//! which task came of it. How far that task is, the ledger of the runs says ([`super::runs`]).
//!
//! What the platform says of an account before a task is sent is a hint: it is asked for once a form is
//! shown, and again when a task was sent or the form comes back after a while.

use std::path::PathBuf;

use codepuppy_cloud::{PreparedTask, RunActivity, RunPhase, Stopping, TaskAdmission, TaskControl, TaskForm};
use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::network::cloud::output::ProjectFolder;
use codepuppy_ui::I18nCatalog;
use feature_account::WebPage;
use feature_customization::cloud_task::{
    CloudTaskAction, CloudTaskFailure, CloudTaskGate, CloudTaskView, CloudTaskWay, cloud_task_field,
};
use feature_customization::{CustomizationChannel, Shown};

use super::*;
use crate::application::extensions_host::PackageView;
use crate::bindings::cloud_task as binding;
use crate::shell::SystemAsk;
use crate::windows::PageTextField;

/// One ability of the catalog that runs in the cloud.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TaskKey {
    package: String,
    entry: String,
}

/// The form of an ability as a page shows it.
pub(crate) struct ShownTask {
    pub(crate) key: TaskKey,
    pub(crate) form: TaskForm,
}

/// How far the form is itself. What the cloud says of its task is not kept here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum TaskStep {
    #[default]
    Open,
    /// The user chooses the folder for the results of this domain-prepared task bound to its originating sign-in.
    Choosing { prepared: PreparedTask },
    /// The task is on its way.
    Sending,
    /// The cloud took the task under this request of `account`.
    Sent { request: RequestId, account: AccountId },
}

/// What a window has in one form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TaskPage {
    /// What was filled in, by field.
    pub(crate) typed: BTreeMap<String, String>,
    pub(crate) step: TaskStep,
    pub(crate) failure: Option<CloudTaskFailure>,
    /// The task itself was refused. What the platform said before it counts again after the next change.
    pub(crate) is_quiet: bool,
    pub(crate) is_copied: bool,
}

/// What a window has of the cloud.
#[derive(Default)]
pub(crate) struct CloudWindow {
    tasks: BTreeMap<TaskKey, TaskPage>,
    /// The kinds of work whose forms it showed as it was last looked at.
    shown: BTreeSet<String>,
    /// Standalone paid cloud tool answers copied in this window.
    copied: BTreeSet<RequestId>,
}

impl WindowPart for CloudWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        self.copied.extend(left.copied);
        for (key, mut page) in left.tasks {
            // Nobody heard meanwhile what came of it. The ledger knows, and a task is started once.
            if matches!(page.step, TaskStep::Choosing { .. } | TaskStep::Sending) {
                page.step = TaskStep::Open;
            }
            self.tasks.entry(key).or_insert(page);
        }
    }
}

fn shows_standalone(state: &WindowState) -> bool {
    state.shows(Surface::Customization)
        && match state.parts.extensions().shown() {
            Shown::List => state.parts.extensions().channel() == CustomizationChannel::Connectors,
            Shown::Package(_) | Shown::Offer { .. } => true,
            Shown::Part { .. } => false,
        }
}

fn task_send_job(
    window: WindowId,
    key: Option<TaskKey>,
    account: AccountId,
    desk: CloudDesk,
    work: impl FnOnce(&CloudDesk) -> binding::Sent + Send + 'static,
) -> Job<CloudScope> {
    let (own_key, lost_key) = (key.clone(), key);
    cloud_job(Some(window), desk, work, move |own: &mut Own<'_, CloudScope>, effects, came| {
        own.admissions.invalidate_all();
        effects.look_again(CloudEffect::FollowTasks);
        let (step, failure, error) = match came {
            binding::Sent::Taken(request) => (TaskStep::Sent { request, account }, None, None),
            binding::Sent::Failed(f) => (TaskStep::Open, Some(f), None),
            binding::Sent::Left => (TaskStep::Open, None, None),
            binding::Sent::Error(e) => (TaskStep::Open, None, Some(e.into())),
        };
        if let Some(page) = own_key.as_ref().and_then(|k| own.window(window)?.tasks.get_mut(k))
            && page.step == TaskStep::Sending
        {
            (page.step, page.is_quiet, page.failure) = (step, failure.is_some(), failure);
        }
        error
    })
    .within(&[Scope::Account])
    .if_lost(move |own, standing, effects| {
        effects.look_again(CloudEffect::FollowTasks);
        if let Some(page) = lost_key.as_ref().and_then(|k| own.window(window)?.tasks.get_mut(k)) {
            (page.step, page.failure) = (TaskStep::Open, standing.is_current().then(binding::unknown_send));
        }
    })
}

impl Own<'_, CloudScope> {
    /// What the cloud said as it was told to stop the tasks of these requests: the forms that sent them say why one
    /// goes on.
    pub(super) fn heard_of_stops(&mut self, stops: &[(RequestId, Stopping)]) {
        for window in self.windows() {
            let pages = self.window(window).into_iter().flat_map(|part| part.tasks.values_mut());
            for page in pages {
                let TaskStep::Sent { request, .. } = &page.step else { continue };
                let Some((_, came)) = stops.iter().find(|(stopped, _)| stopped == request) else { continue };
                page.failure = binding::stop_failure(came);
            }
        }
    }
}

impl TaskPage {
    pub(crate) fn run_for_form<'a>(
        &self,
        form: &TaskForm,
        account: Option<&AccountId>,
        runs: &'a [RunActivity],
    ) -> Option<&'a RunActivity> {
        match &self.step {
            TaskStep::Sent { request, account } => form.attached_run(Some((request, account)), None, runs),
            TaskStep::Open => form.attached_run(None, account, runs),
            TaskStep::Choosing { .. } | TaskStep::Sending => None,
        }
    }
}

impl HostCore {
    /// What the account that is signed in runs or ran in the cloud.
    fn runs_of_mine(&self) -> Vec<RunActivity> {
        let known = self.cloud.host.read().zip(self.cloud_account());
        known.map(|(jobs, account)| jobs.activity(&account)).unwrap_or_default()
    }

    /// The forms the abilities page of `window` shows, in their order. The one that checks code takes it from
    /// a project and has no fields.
    pub(super) fn shown_tasks(&self, window: WindowId) -> Vec<ShownTask> {
        let state = self.windows.get(&window).filter(|state| state.shows(Surface::Customization));
        let Some(shown) = state.map(|state| state.parts.extensions().shown()) else { return Vec::new() };
        let view = self.extensions.view();
        let (package, only, entries) = match shown {
            Shown::Package(item) => {
                let of = |row: &&PackageView| (&row.package.key.id, &row.package.key.scope) == (&item.id, &item.scope);
                (&item.id, None, view.packages.iter().find(of).map(|row| &row.cloud))
            }
            Shown::Offer { package, part } => {
                let offered = view.catalog.iter().find(|offer| offer.definition.id == *package);
                (package, part.as_deref(), offered.map(|offer| &offer.definition.cloud))
            }
            Shown::List | Shown::Part { .. } => return Vec::new(),
        };
        entries
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let (id, form) = TaskForm::catalog_entry(entry, only)?;
                Some(ShownTask { key: TaskKey { package: package.as_str().to_owned(), entry: id }, form })
            })
            .collect()
    }

    /// Whether the account may send a task now. A credential that ran out is renewed as the task is sent.
    fn task_gate(&self) -> CloudTaskGate {
        if self.cloud.host.access(self.account.epoch()).state == CloudAccessState::Ready {
            return CloudTaskGate::Ready;
        }
        let is_in = self.cloud.host.account.as_ref().is_some_and(|(service, _)| {
            let snapshot = service.snapshot();
            snapshot.epoch == self.account.epoch() && snapshot.auth_state == codepuppy_account::AuthState::SignedIn
        });
        match (is_in, self.cloud.host.is_unread()) {
            (false, _) => CloudTaskGate::SignedOut,
            (true, true) => CloudTaskGate::Recovering,
            (true, false) => CloudTaskGate::Ready,
        }
    }

    /// The forms of [`Self::shown_tasks`] and any undelivered paid cloud work entries as the page draws them.
    pub(in crate::application) fn cloud_task_views(&self, window: WindowId) -> Vec<CloudTaskView> {
        let Some(state) = self.windows.get(&window) else { return Vec::new() };
        let shown = self.shown_tasks(window);
        let runs = if state.shows(Surface::Customization) { self.runs_of_mine() } else { Vec::new() };
        let cloud = state.parts.cloud();
        let account = self.cloud_account();
        let input = binding::PageInput {
            shown: &shown,
            pages: &cloud.tasks,
            copied: &cloud.copied,
            runs: &runs,
            account: account.as_ref(),
            epoch: self.account.epoch(),
            gate: self.task_gate(),
            admissions: &self.cloud.admissions,
            is_told: matches!(state.parts.extensions().shown(), Shown::Offer { .. }),
            include_standalone: shows_standalone(state),
        };
        binding::page_views(&input, &I18nCatalog::new(self.kernel.locale), |job| self.cloud.is_stop_asked(job))
    }

    /// The form that has the field at `index` of the page, with that field.
    fn task_field(&self, window: WindowId, index: usize) -> Option<(TaskKey, codepuppy_cloud::TaskField)> {
        let shown = self.shown_tasks(window).into_iter();
        let mut fields =
            shown.flat_map(|ShownTask { key, form }| form.fields.into_iter().map(move |field| (key.clone(), field)));
        fields.nth(index)
    }

    /// The text field keyed `key` of a form `window` shows, with what is in it.
    pub(in crate::application) fn cloud_task_text(
        &self,
        window: WindowId,
        key: &str,
    ) -> Option<(PageTextField, String)> {
        let index = cloud_task_field(key)?;
        let (task, field) = self.task_field(window, index)?;
        let TaskControl::Text { is_long, .. } = field.control else { return None };
        let blank = TaskPage::default();
        let page = self.windows.get(&window)?.parts.cloud().tasks.get(&task).unwrap_or(&blank);
        let text = page.typed.get(&field.name).cloned().unwrap_or_else(|| {
            let (runs, acct) = (self.runs_of_mine(), self.cloud_account());
            self.shown_tasks(window)
                .into_iter()
                .find(|s| s.key == task)
                .and_then(|s| {
                    s.form
                        .effective_values(&page.typed, page.run_for_form(&s.form, acct.as_ref(), &runs))
                        .remove(&field.name)
                })
                .unwrap_or_default()
        });
        Some((PageTextField::CloudTask { field: index, is_long }, text))
    }

    /// Changes what `window` has in the form `key`; `None` when it is closed.
    fn on_task<T>(&mut self, window: WindowId, key: &TaskKey, change: impl FnOnce(&mut TaskPage) -> T) -> Option<T> {
        let mut own = self.own::<CloudScope>();
        own.window(window).map(|part| change(part.tasks.entry(key.clone()).or_default()))
    }

    /// Puts `text` in the field at `index` of the page of `window`.
    pub(in crate::application) fn type_in_task(&mut self, window: WindowId, index: usize, text: String) {
        if let Some((key, field)) = self.task_field(window, index) {
            self.fill_in_task(window, &key, field.name, Some(text));
        }
    }

    fn fill_in_task(&mut self, window: WindowId, key: &TaskKey, field: String, value: Option<String>) {
        self.on_task(window, key, |page| {
            match value {
                Some(value) => page.typed.insert(field, value),
                None => page.typed.remove(&field),
            };
            page.is_quiet = false;
        });
        self.windows.redraw(window);
    }

    /// Asks for the folder of the results of the task at `index`, and sends it then.
    fn begin_task(&mut self, window: WindowId, index: usize) -> Result<(), HostError> {
        let shown = self.shown_tasks(window).into_iter().nth(index);
        let Some(ShownTask { key, form }) = shown.filter(|_| self.task_gate() == CloudTaskGate::Ready) else {
            return Ok(());
        };
        let current = AccountNow { epoch: self.account.epoch(), id: self.cloud_account() };
        let runs = self.runs_of_mine();
        let is_begun = self.on_task(window, &key, |page| {
            let run = page.run_for_form(&form, current.id.as_ref(), &runs);
            let is_busy = matches!(page.step, TaskStep::Choosing { .. } | TaskStep::Sending)
                || run.is_some_and(|r| !r.may_begin_from_form());
            let values = form.effective_values(&page.typed, run);
            let Some(prepared) = form.prepare_or_reask(&values, run, &current).filter(|_| !is_busy) else {
                return false;
            };
            (page.step, page.failure, page.is_quiet, page.is_copied) =
                (TaskStep::Choosing { prepared }, None, false, false);
            true
        });
        if is_begun == Some(true) {
            self.windows.ask_system(window, SystemAsk::TaskFolder(key));
        }
        Ok(())
    }

    /// The folder for the results of the task `key` was chosen, or none was.
    fn send_task(&mut self, window: WindowId, key: TaskKey, folder: Option<PathBuf>) -> Result<(), HostError> {
        let step = self.on_task(window, &key, |page| std::mem::take(&mut page.step));
        let (Some(TaskStep::Choosing { prepared }), Some(folder)) = (step, folder) else { return Ok(()) };
        let current = AccountNow { epoch: self.account.epoch(), id: self.cloud_account() };
        prepared.check_current(&current).map_err(HostError::Cloud)?;
        let account = prepared.account().clone();
        let resend_of = prepared.resend_of().cloned();
        let desk = self.cloud_desk()?;
        let catalog = I18nCatalog::new(self.kernel.locale);
        let work = move |desk: &CloudDesk| {
            let Ok(folder) = ProjectFolder::open(&folder).and_then(|p| p.canonical_directory()) else {
                return binding::Sent::Failed(binding::no_folder());
            };
            let (_, call) = match prepared.authorize(&desk.current_account(), folder) {
                Ok(authorized) => authorized,
                Err(error) => return binding::sent(Err(error), &catalog),
            };
            let res = match &resend_of {
                Some(id) => desk.run(|jobs, planner, ctx| jobs.send_again(id, &call, planner, ctx)),
                None => desk.send(&call),
            };
            binding::sent(res, &catalog)
        };
        self.submit(task_send_job(window, Some(key.clone()), account, desk, work))?;
        self.on_task(window, &key, |page| page.step = TaskStep::Sending);
        Ok(())
    }

    /// Asks the platform about the kinds of work whose forms are shown, and fetches any due paid
    /// generated images at zero extra cost. Returns whether it asked.
    pub(super) fn ask_admissions(&mut self) -> bool {
        let mut moved = false;
        if !self.cloud.fetching_image
            && let (Some(jobs), Some(account)) = (self.cloud.host.read(), self.cloud_account())
            && let Some(due) = jobs.due_images(&account, self.cloud.host.clock.monotonic()).into_iter().next()
            && let Ok(desk) = self.cloud_desk()
        {
            let job = cloud_job(
                None,
                desk,
                move |desk| fetch_due_image(desk, &due),
                |own: &mut Own<'_, CloudScope>, effects, ()| {
                    own.fetching_image = false;
                    effects.look_again(CloudEffect::FollowTasks);
                    None
                },
            )
            .for_its_account()
            .within(&[Scope::Account]);
            if self.submit(job.lost_untold().if_lost(|own, _, _| own.fetching_image = false)).is_ok() {
                self.cloud.fetching_image = true;
                moved = true;
            }
        }
        let (epoch, now) = (self.account.epoch(), self.cloud.host.clock.monotonic());
        self.cloud.admissions.retain_epoch(epoch);
        let is_ready = self.task_gate() == CloudTaskGate::Ready;
        for window in self.windows.ids() {
            let shown: BTreeSet<_> = if is_ready {
                self.shown_tasks(window).into_iter().map(|s| s.form.kind).collect()
            } else {
                BTreeSet::new()
            };
            let before = self
                .own::<CloudScope>()
                .window(window)
                .map(|part| std::mem::replace(&mut part.shown, shown.clone()))
                .unwrap_or_default();
            self.cloud.admissions.note_window_shown(epoch, now, &before, &shown);
        }
        let due = self.cloud.admissions.due(|k| self.windows.values().any(|s| s.parts.cloud().shown.contains(k)));
        due.into_iter().fold(moved, |any, kind| self.ask_admission(kind, epoch) | any)
    }

    fn ask_admission(&mut self, kind: String, epoch: AccountEpoch) -> bool {
        let Ok(desk) = self.free_cloud_desk() else { return false };
        let call = CloudToolCall {
            task: Some(kind.clone()),
            ..CloudToolCall::new(FirstPartyCloudTool::AccountStatus, Vec::new())
        };
        let (answered, lost) = (kind.clone(), kind.clone());
        let job = cloud_job(
            None,
            desk,
            move |desk| (TaskAdmission::from_outcome(desk.send(&call).as_ref()), desk.clock.monotonic()),
            move |own: &mut Own<'_, CloudScope>, _, (said, at)| {
                own.admissions.settle(&answered, epoch, said, at);
                None
            },
        )
        .within(&[Scope::Account])
        .lost_untold()
        .if_lost(move |own, _, _| own.admissions.lost(&lost, epoch));
        if self.submit(job).is_err() {
            return false;
        }
        self.cloud.admissions.mark_asked(&kind);
        true
    }

    /// The task or standalone cloud work entry at `index` of `window`.
    fn task_run(&self, window: WindowId, index: usize) -> Option<(Option<TaskKey>, RunActivity)> {
        let state = self.windows.get(&window)?;
        let shown = self.shown_tasks(window);
        let (account, runs, blank) = (self.cloud_account(), self.runs_of_mine(), TaskPage::default());
        if let Some(ShownTask { key, form }) = shown.get(index) {
            let page = state.parts.cloud().tasks.get(key).unwrap_or(&blank);
            return Some((Some(key.clone()), page.run_for_form(form, account.as_ref(), &runs)?.clone()));
        }
        let claimed: BTreeSet<_> = shown
            .iter()
            .filter_map(|ShownTask { key, form }| {
                state.parts.cloud().tasks.get(key).unwrap_or(&blank).run_for_form(form, account.as_ref(), &runs)
            })
            .map(|r| r.request_id.clone())
            .collect();
        let extra = shows_standalone(state)
            .then(|| runs.iter().filter(|r| r.is_unclaimed_attention(&claimed)).nth(index.checked_sub(shown.len())?))
            .flatten()?;
        Some((None, extra.clone()))
    }

    fn bind_task_job(&mut self, window: WindowId, index: usize) -> Option<CloudJobId> {
        let (key, run) = self.task_run(window, index)?;
        let (job, request, account) = (run.job?, run.request_id, run.account);
        if let Some(key) = key {
            self.on_task(window, &key, |p| (p.step, p.failure) = (TaskStep::Sent { request, account }, None));
        }
        Some(job)
    }

    /// Has the cloud stop the task of the form at `index`. The form says why it could not.
    fn cancel_task(&mut self, window: WindowId, index: usize) -> Result<(), HostError> {
        self.bind_task_job(window, index).map_or(Ok(()), |job| self.stop_job(Some(window), job))
    }

    /// Retries an unheard task under its persisted key/body, or delivers pending files/images immediately.
    fn retry_task_files(&mut self, window: WindowId, index: usize) {
        let Some((key, run)) = self.task_run(window, index) else { return };
        if run.phase == RunPhase::Unconfirmed && run.request_body.is_some() {
            let Ok(desk) = self.cloud_desk() else { return };
            let (request_id, catalog) = (run.request_id, I18nCatalog::new(self.kernel.locale));
            let job = task_send_job(window, key.clone(), run.account, desk, move |desk| {
                binding::sent(desk.run(|j, p, c| j.resend_persisted(&request_id, p, c)), &catalog)
            });
            if self.submit(job).is_ok()
                && let Some(ref k) = key
            {
                self.on_task(window, k, |page| page.step = TaskStep::Sending);
            }
            return;
        }
        if self.bind_task_job(window, index).zip(self.cloud.host.read()).is_some_and(|(job, jobs)| jobs.hurry(&job))
            || self.cloud.host.read().is_some_and(|jobs| jobs.hurry_request(&run.request_id))
        {
            self.follow_cloud_tasks();
        }
    }

    fn copy_answer(&mut self, window: WindowId, index: usize) {
        let Some((key, run)) = self.task_run(window, index) else { return };
        let Some(text) = run.answer else { return };
        self.windows.ask_system(window, SystemAsk::Copy { text, is_chat: false });
        match key {
            Some(key) => {
                self.on_task(window, &key, |page| page.is_copied = true);
            }
            None if let Some(part) = self.own::<CloudScope>().window(window) => {
                part.copied.insert(run.request_id);
            }
            None => {}
        }
    }

    fn open_task_file(&mut self, window: WindowId, index: usize, file: usize) -> Result<(), HostError> {
        let Some((_, run)) = self.task_run(window, index) else { return Ok(()) };
        let Some((folder, path)) = run.order.map(|o| o.folder).zip(run.saved_files.get(file).cloned()) else {
            return Ok(());
        };
        self.open_file_of(window, folder, path)
    }
}

impl DesktopHost {
    /// A press on one of the forms the abilities page of `window` shows.
    pub(in crate::application) fn cloud_task_action(
        &self,
        window: WindowId,
        action: CloudTaskAction,
    ) -> Result<(), HostError> {
        if let CloudTaskAction::GoOn { way: CloudTaskWay::SignIn, .. } = action {
            let edition = self.core.borrow().account.edition().unwrap_or_default();
            return self.account_action(window, AccountAction::SignIn(edition));
        }
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
        match action {
            CloudTaskAction::Choose { field, option } => {
                if let Some((key, field)) = core.task_field(window, field)
                    && let TaskControl::Choice { options, .. } = &field.control
                {
                    let value = option.and_then(|option| options.get(option)).map(|(value, _)| value.clone());
                    core.fill_in_task(window, &key, field.name, value);
                }
                Ok(())
            }
            CloudTaskAction::Start(task) => core.begin_task(window, task),
            CloudTaskAction::Cancel(task) => core.cancel_task(window, task),
            CloudTaskAction::Dismiss(task) => {
                if let Some((key, run)) = core.task_run(window, task).filter(|(_, run)| run.may_put_aside())
                    && let (Some(jobs), Some(acct)) = (core.cloud.host.read(), core.cloud_account())
                    && jobs
                        .put_aside(&run.request_id, &acct, core.cloud.host.storage.as_ref())
                        .map_err(HostError::Cloud)?
                {
                    if let Some(key) = key {
                        core.on_task(window, &key, |p| *p = TaskPage::default());
                    }
                    if let Some(part) = core.own::<CloudScope>().window(window) {
                        part.copied.remove(&run.request_id);
                    }
                }
                Ok(())
            }
            CloudTaskAction::CopyAnswer(task) => {
                core.copy_answer(window, task);
                Ok(())
            }
            CloudTaskAction::OpenFile { task, file } => core.open_task_file(window, task, file),
            CloudTaskAction::GoOn { task, way: CloudTaskWay::Retry } => {
                core.retry_task_files(window, task);
                Ok(())
            }
            CloudTaskAction::GoOn { way: CloudTaskWay::TopUp, .. } => core.open_web(window, WebPage::TopUp),
            CloudTaskAction::GoOn { .. } => core.open_web(window, WebPage::Account),
        }
    }

    /// The dialog [`SystemAsk::TaskFolder`] opened in `window` was closed: with a folder, without one, or it
    /// never came.
    pub(crate) fn task_folder_chosen(
        &self,
        window: WindowId,
        key: TaskKey,
        chosen: Result<Option<PathBuf>, SystemFailure>,
    ) {
        let mut core = self.core.borrow_mut();
        let done = match chosen {
            Ok(folder) => core.send_task(window, key, folder),
            Err(_) => {
                core.on_task(window, &key, |page| {
                    (page.step, page.failure) = (TaskStep::Open, Some(binding::no_folder()))
                });
                Ok(())
            }
        };
        if let Err(error) = done {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }
}
