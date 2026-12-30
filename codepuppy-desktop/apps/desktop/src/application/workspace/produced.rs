//! What was made in the open folders: the documents a chat and its subagents wrote, as the record of their tool calls has
//! them, and the files of the tasks of the project, as they lie there. A document that passed the check of its tool is
//! marked for as long as it is still that file.

use codepuppy_cloud::{Delivery, RunActivity};
use codepuppy_contracts::entities::RequestId;
use codepuppy_preview::is_document;
use codepuppy_ui::I18nCatalog;
use codepuppy_workspace::{
    ChatFound, ChatOutput, ChatReads, Made, OwedRun, ProjectFound, ProjectReads, SavedRun, ToolWrite, TurnFile,
};
use feature_workspace::{ProducedState, TasksView};

use super::chat_reads::ChatReader;
use super::*;
use crate::application::engine_events::Wanted;
use crate::bindings::produced::{self as binding, Clock, Produced};

/// How far the files of a task are: once that is another one, those in the folder are looked at again.
type TaskMark = (RequestId, Option<Delivery>, usize);

/// What was made in the folders and the chats that windows show.
#[derive(Default)]
pub(super) struct ProducedFiles {
    chats: ChatReads<ChatOutput>,
    projects: ProjectReads<Vec<TaskMark>>,
}

impl ProducedFiles {
    pub fn clear(&mut self) {
        self.chats.clear();
        self.projects.clear();
    }

    /// Forgets the chats and the folders that no window is in any more.
    pub fn keep(&mut self, chats: &BTreeSet<SessionId>, projects: &BTreeSet<CanonicalDirectory>) {
        self.chats.keep(chats);
        self.projects.keep(projects);
    }
}

const PRODUCED: ChatReader<ChatOutput> =
    ChatReader { kept: |own| &mut own.produced.chats, subject: "conversation.files", wanted: Wanted::Files };

/// `task` as its folder lists it, whose files are not all there though it is over.
fn owed_of(task: &RunActivity) -> Option<OwedRun> {
    task.owes()?;
    Some(OwedRun {
        run: task.job.as_ref()?.as_str().to_owned(),
        ended_at: task.over_at(),
        session: task.order.as_ref().and_then(|order| order.session.clone()),
    })
}

/// Whether the cloud calls `task` `run`.
fn is_run(task: &RunActivity, run: &str) -> bool {
    task.job.as_ref().is_some_and(|job| job.as_str() == run)
}

impl WorkspaceScope {
    /// Where the file `name` of the task `run`, which the cloud calls `id`, is saved in `project`, as far as somebody looked.
    pub(in crate::application) fn saved_file(
        &self,
        project: &CanonicalDirectory,
        run: &str,
        id: Option<&str>,
        name: &str,
    ) -> Option<String> {
        let ProjectFound::Is(output) = self.produced.projects.of(project) else { return None };
        output.saved(run, id, name).map(|file| file.path.clone())
    }

    /// The files of the turn of `session` that `opened` began, whose calls say that they `made` some in `folder`.
    pub(in crate::application) fn files_of_turn(
        &self,
        session: &SessionId,
        opened: &MessageId,
        made: (Option<&CanonicalDirectory>, &[String]),
    ) -> Vec<TurnFile> {
        self.turn_files.listed(session, opened, made, is_document)
    }

    /// What names the files an automation run wrote or changed in the folder it worked in, off the UI thread.
    pub(in crate::application) fn files_of_a_run(
        &self,
    ) -> impl FnOnce(&CanonicalDirectory, Vec<ToolWrite>) -> Vec<String> + Send + 'static {
        let disk = self.disk.clone();
        move |folder, writes| disk.written(folder, writes).into_iter().map(|file| file.path).collect()
    }

    /// The engine that was started to say what `session` wrote runs, or does not.
    pub(in crate::application) fn files_engine_started(&mut self, session: &SessionId, runs: bool) {
        self.produced.chats.engine_started(session, runs);
    }
}

impl Own<'_, WorkspaceScope> {
    /// What the engine said of the last turns of `chats` is known of these turns from now on.
    pub(super) fn hear_of_turns(&mut self, chats: &BTreeSet<SessionId>) {
        self.turn_files.keep(chats);
        for session in chats {
            let WorkspaceScope { reviews, turn_files, .. } = &mut **self;
            if reviews.known(session).is_some_and(|review| turn_files.hear(session, review)) {
                self.redraw_chat(session);
            }
        }
    }

    /// The user looks at what was made in the folder of `window` now: it may be more than there was.
    pub(super) fn look_at_made(&mut self, window: WindowId) {
        if let Some(project) = self.chat(window).map(|chat| chat.directory.clone()) {
            self.produced.projects.look_again(&project);
        }
    }

    /// Checks the documents of `workspace` again of which `changed` names one: it may not be the file its
    /// tool checked any more.
    pub(super) fn check_produced(&mut self, workspace: &WorkspaceId, changed: impl Fn(&str) -> bool) {
        let shares = self.windows().into_iter().filter_map(|window| self.chat(window));
        let sessions: BTreeSet<SessionId> =
            shares.filter(|chat| chat.workspace == *workspace).filter_map(|chat| chat.session.clone()).collect();
        for session in sessions {
            let is_one = |output: &ChatOutput| output.files.iter().any(|file| changed(&file.path));
            self.produced.chats.look_again(&session, is_one);
        }
    }

    /// Reads what could not be read of what was made.
    pub(super) fn read_produced_again(&mut self, window: WindowId) -> Result<(), HostError> {
        let session = self.chat(window).ok_or(HostError::NoWorkspace)?.session.clone();
        if let Some(session) =
            session.filter(|session| matches!(self.produced.chats.of(session), Some(ChatFound::Failed)))
        {
            self.produced.chats.start_over(&session);
        }
        self.look_at_made(window);
        Ok(())
    }
}

impl HostCore {
    /// The tasks for `project` that the account runs or ran in the cloud. Joins the cloud with who is signed in.
    fn tasks_in(&self, project: &CanonicalDirectory) -> Vec<RunActivity> {
        let is_for = |task: &RunActivity| task.order.as_ref().is_some_and(|order| order.folder == *project);
        self.runs_of_mine().into_iter().filter(is_for).collect()
    }

    /// The documents and the tasks a window lists of what was made in the folder of its chat; `None` without one.
    /// Joins what the workspace found with the tasks of the cloud and the clock of the shell.
    pub(super) fn produced_state(&self, state: &WindowState) -> Option<(ProducedState, TasksView)> {
        let (chat, ProducedFiles { chats, projects }) = (state.chat.as_ref()?, &self.workspace.produced);
        let (session, project) = (chat.session.as_ref(), projects.of(&chat.directory));
        let tasks = self.tasks_in(&chat.directory);
        let owed: Vec<OwedRun> = tasks.iter().filter_map(owed_of).collect();
        let scope = state.parts.workspace().view.produced_scope;
        let wrote = session.and_then(|session| chats.of(session));
        let made = Made::of(session, wrote, (project, &owed), scope == ProducedScope::Chat);
        let trouble = |run: &str| tasks.iter().filter(|task| is_run(task, run)).find_map(RunActivity::owes);
        let clock = Clock { now: self.kernel.clock.now_utc(), offset: &|at| self.shell.offset_at(at) };
        let found = Produced { made, project, trouble: &trouble };
        Some(binding::produced(scope, found, &clock, &I18nCatalog::new(state.summary.locale)))
    }

    /// Has the engine say what the chat `session` wrote. Joins the workspace with the engine and how far the chat is.
    pub(super) fn read_produced(&mut self, window: WindowId, session: SessionId, directory: CanonicalDirectory) {
        let disk = self.workspace.disk.clone();
        self.read_chat(&PRODUCED, window, session, true, move |engine, session, generation| {
            Some(match engine.tool_writes(session, generation)? {
                Ok(wrote) => ChatFound::Is(disk.finished(&directory, wrote, is_document)),
                Err(_) => ChatFound::Failed,
            })
        });
    }

    /// Looks at the files of the tasks in `project`, unless none went on since it was looked at. Joins the workspace
    /// with the tasks of the cloud.
    pub(super) fn read_project(&mut self, project: &CanonicalDirectory) {
        let mark_of = |task: RunActivity| (task.request_id, task.delivery, task.saved_files.len());
        let mark: Vec<TaskMark> = self.tasks_in(project).into_iter().map(mark_of).collect();
        if !self.workspace.produced.projects.is_due(project, &mark) {
            return;
        }
        let end = |project: CanonicalDirectory, runs: Option<Vec<SavedRun>>| -> Settle<WorkspaceScope> {
            Box::new(move |own, _, _| {
                own.produced.projects.ended(&project, runs);
                None
            })
        };
        let (files, of, unread) = (Arc::clone(&self.workspace.disk.files), project.clone(), project.clone());
        let read = folder_job(move || {
            let runs = files.runs(&of).ok();
            end(of, runs)
        });
        let read = read.if_lost(move |own, _, _| {
            own.produced.projects.ended(&unread, None);
        });
        if self.submit(read).is_ok() {
            self.workspace.produced.projects.begun(project, mark);
        }
    }

    /// Has the files fetched that the cloud still has of the task `run` in the folder of `window`. Joins that folder
    /// with the tasks of the cloud.
    pub(super) fn fetch_run(&mut self, window: WindowId, run: &str) -> Result<(), HostError> {
        let project = self.chat_of(window)?.directory;
        if let Some(task) = self.tasks_in(&project).into_iter().find(|task| is_run(task, run)) {
            self.retry_task(window, None, &task.request_id);
        }
        Ok(())
    }
}
