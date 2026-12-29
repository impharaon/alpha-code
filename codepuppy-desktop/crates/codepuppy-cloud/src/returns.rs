//! The tasks that are back: each ended, its files are here, and whoever ordered it is to go on with them. For whom it is
//! and which engine has it stands on the task itself, and one that was to end does not come back at all. It leaves once
//! an engine took it, or once nobody goes on with it; what it made stays either way.

use codepuppy_contracts::entities::{
    AccountId, AutomationRunId, CanonicalDirectory, CloudJobId, EngineGeneration, SessionId,
};
use codepuppy_contracts::ports::MonotonicInstant;
use serde::{Deserialize, Serialize};

use crate::CloudStoragePorts;
use crate::delivery::{DueRun, FileDeliveryState, STATUS_FILE, Tries};
use crate::jobs::CloudJobService;

/// A task of a chat that ended and whose files are here, until that chat goes on with them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunReturn {
    /// Whose it is. The chat goes on for nobody else.
    pub account: AccountId,
    pub job: CloudJobId,
    /// The project of the chat.
    pub folder: CanonicalDirectory,
    pub session: SessionId,
    /// The run of an automation it is for; none where it is for whoever reads that chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<AutomationRunId>,
    /// What is here now, below [`Self::saved_in`].
    pub files: Vec<String>,
    /// The engine that was given it last. None outlives this process, so the next one gives it anew.
    #[serde(skip)]
    given: Option<Given>,
}

/// An engine that was given a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Given {
    to: EngineGeneration,
    /// It did not say yet what it does with it.
    has_it: bool,
    /// How often it could not take it, and when it said so last.
    refused: Option<Tries>,
    /// How often it had opened the project by then.
    openings: u32,
}

/// What an engine says of itself before it is given a task.
#[derive(Clone, Copy)]
pub struct TakingEngine<'a> {
    pub generation: EngineGeneration,
    /// How often it opened a project so far. It works in none it did not open.
    pub openings: &'a dyn Fn(&CanonicalDirectory) -> u32,
    /// Whether it was told that nobody attends a chat. Before that it would ask somebody.
    pub is_unattended: &'a dyn Fn(&SessionId) -> bool,
}

/// What is to be done about the tasks that are back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackDue {
    /// These go to the engine now.
    pub go: Vec<RunReturn>,
    /// Nobody goes on with these any more.
    pub over: Vec<CloudJobId>,
}

impl RunReturn {
    /// `due`, whose files are saved; `None` where nobody goes on with it: a form ordered it, or it was to end.
    pub(crate) fn of(due: &DueRun) -> Option<Self> {
        let made = due.files.iter().filter(|file| file.state == FileDeliveryState::Delivered);
        Some(Self {
            account: due.account.clone(),
            job: due.job.clone(),
            folder: due.order.folder.clone(),
            session: due.order.session.clone().filter(|_| !due.stop_wanted)?,
            run: due.order.run.clone(),
            // How it ended is always there, also when it made nothing.
            files: [STATUS_FILE.to_owned()].into_iter().chain(made.map(|file| file.saved_path.clone())).collect(),
            given: None,
        })
    }

    /// Where its files are, from its project on.
    pub fn saved_in(&self) -> [&str; 3] {
        [".codepuppy", "runs", self.job.as_str()]
    }

    /// The task as it goes to `engine` `now`, if it does: that works in the project and was not given it yet, or could
    /// not take it and had its pause or opened the project anew since.
    fn goes_to(mut self, engine: &TakingEngine<'_>, now: MonotonicInstant) -> Option<Self> {
        let openings = (engine.openings)(&self.folder);
        let before = self.given.filter(|given| given.to == engine.generation);
        let refused = before.filter(|given| given.openings == openings).and_then(|given| given.refused);
        let is_free = before.is_none_or(|given| !given.has_it && refused.is_none_or(|refused| refused.is_over(now)));
        let works_there = openings > 0 && (self.run.is_none() || (engine.is_unattended)(&self.session));
        self.given = Some(Given { to: engine.generation, has_it: true, refused, openings });
        (is_free && works_there).then_some(self)
    }
}

impl CloudJobService {
    /// The tasks of `account` that are back and whose chat has not gone on with them, oldest first.
    pub fn returns(&self, account: &AccountId) -> Vec<RunReturn> {
        self.ledger().document.returns.iter().filter(|back| back.account == *account).cloned().collect()
    }

    /// What is to be done `now` about the tasks of `account` that are back, with `engine` there to take them. `goes_on`
    /// says whether a run of an automation is still to go on with what its tasks made, and `None` while nobody can say
    /// it: those wait until somebody can. The ones for a chat wait for nobody's word.
    pub fn back_due(
        &self,
        account: &AccountId,
        engine: &TakingEngine<'_>,
        goes_on: &dyn Fn(&AutomationRunId) -> Option<bool>,
        now: MonotonicInstant,
    ) -> Option<BackDue> {
        let mut due = BackDue::default();
        for back in self.returns(account) {
            match back.run.as_ref().map_or(Some(true), goes_on) {
                Some(true) => due.go.extend(back.goes_to(engine, now)),
                Some(false) => due.over.push(back.job),
                None => {}
            }
        }
        (due != BackDue::default()).then_some(due)
    }

    /// Does what is `due` about them. `give` hands one to its engine and says whether that has it now. One that left the
    /// record meanwhile, because the user wants it to end, is given to nobody.
    pub fn give_back(
        &self,
        due: &BackDue,
        give: impl Fn(&RunReturn) -> bool,
        now: MonotonicInstant,
        storage: &dyn CloudStoragePorts,
    ) {
        for back in &due.go {
            let is_there = self.with_return(&back.job, |known| known.given = back.given);
            if let Some(given) = back.given.filter(|_| is_there && !give(back)) {
                self.not_taken(&back.job, given.to, now);
            }
        }
        self.back_leaves(|back| due.over.contains(&back.job), storage);
    }

    /// The engine `by` said what it did with `job`. Its chat goes on with it or is gone where that `is_taken`, and the
    /// task leaves. Otherwise it could not take it at that moment, and is given it again after a pause.
    pub fn back_answered(
        &self,
        job: &CloudJobId,
        by: EngineGeneration,
        is_taken: bool,
        now: MonotonicInstant,
        storage: &dyn CloudStoragePorts,
    ) {
        if is_taken {
            self.back_leaves(|back| back.job == *job, storage);
        } else {
            self.not_taken(job, by, now);
        }
    }

    /// `account` wants `job` to end, which it did before. Nobody goes on with what it made.
    pub(crate) fn comes_back_no_more(&self, job: &CloudJobId, account: &AccountId, storage: &dyn CloudStoragePorts) {
        let is_news = {
            let document = &mut self.ledger().document;
            let mut due = document.due.iter_mut().filter(|due| due.job == *job && due.account == *account);
            due.next().is_some_and(|due| !std::mem::replace(&mut due.stop_wanted, true))
        };
        if is_news {
            self.persist_best_effort(storage);
        }
        self.back_leaves(|back| back.job == *job && back.account == *account, storage);
    }

    fn not_taken(&self, job: &CloudJobId, by: EngineGeneration, now: MonotonicInstant) {
        self.with_return(job, |back| {
            if let Some(given) = back.given.as_mut().filter(|given| given.to == by) {
                (given.has_it, given.refused) = (false, Some(Tries::next(given.refused, now)));
            }
        });
    }

    /// Has `change` made to the task `job`. Returns whether it is back and there.
    fn with_return(&self, job: &CloudJobId, change: impl FnOnce(&mut RunReturn)) -> bool {
        self.ledger().document.returns.iter_mut().find(|back| back.job == *job).map(change).is_some()
    }

    /// Nobody waits any more for the tasks that `leave`.
    fn back_leaves(&self, leave: impl Fn(&RunReturn) -> bool, storage: &dyn CloudStoragePorts) {
        let is_news = {
            let returns = &mut self.ledger().document.returns;
            let known = returns.len();
            returns.retain(|back| !leave(back));
            returns.len() < known
        };
        if is_news {
            self.persist_best_effort(storage);
        }
    }
}
