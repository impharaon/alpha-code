//! The runs nobody attends: what of them gets to the windows, and that what they ask is taken back, since nobody is
//! there to answer (EP-10).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, SessionId};
use codepuppy_contracts::session::{ElicitationOwner, ElicitationPrompt, ElicitationRequestId, ElicitationResolution};
use codepuppy_session::{ControlFailure, ElicitationReply, Helper};

use crate::client::wire::lock;
use crate::connection::{EngineReadError, Lineage, SessionLine};
use crate::sse::{EngineElicitation, EngineLiveNotification};

/// How often the engine is told at most that a question of a run nobody attends is taken back, while it
/// does not say whether it heard that and still names the question.
const TAKE_BACK_ATTEMPTS: usize = 2;

/// A question of a run nobody attends: the engine that asks, the session it asks for and its id.
pub type UnattendedQuestion = (EngineGeneration, SessionId, ElicitationRequestId);

/// The sessions of the automation runs nobody attends now.
#[derive(Default)]
pub struct UnattendedRuns {
    /// Each with the project it works in; `None` for the engine's own folder.
    sessions: Mutex<BTreeMap<SessionId, Option<CanonicalDirectory>>>,
    /// The questions of those runs that were taken back, or are being.
    taken_back: Mutex<BTreeSet<UnattendedQuestion>>,
}

impl UnattendedRuns {
    /// Nobody attends `sessions`, each with the project it works in, from now on, and somebody every other one.
    pub fn are(&self, sessions: BTreeMap<SessionId, Option<CanonicalDirectory>>) {
        *lock(&self.sessions) = sessions;
    }

    /// Where they work, the ones without a project in the folder the engine calls its `own`.
    pub fn folders(&self, own: impl Fn() -> Option<CanonicalDirectory>) -> BTreeSet<CanonicalDirectory> {
        let projects: Vec<_> = lock(&self.sessions).values().cloned().collect();
        projects.into_iter().filter_map(|project| project.or_else(&own)).collect()
    }

    /// What the windows hear of `said`. A run nobody attends is looked up, never followed, and what it
    /// asks for is its engine's to decide: nothing of its session gets here, except that a question
    /// of it is due to be [taken back](Self::take_back). A session that was not `is_prompted` from here may work for such
    /// a run, which only the engine can tell. It is read first then, and what it asks for comes with that.
    pub fn for_the_windows(
        &self,
        said: EngineLiveNotification,
        is_prompted: impl FnOnce(&SessionId) -> bool,
    ) -> Option<EngineLiveNotification> {
        let sessions = lock(&self.sessions);
        let session = match &said {
            EngineLiveNotification::SessionEvent { session, .. }
            | EngineLiveNotification::HistoryRequired { session }
            | EngineLiveNotification::HelperStarted(Helper { works_for: session, .. })
            | EngineLiveNotification::ApprovalSettled { session, .. } => session,
            EngineLiveNotification::ApprovalAsked(asked) => &asked.session,
            EngineLiveNotification::ElicitationAsked(EngineElicitation {
                prompt: ElicitationPrompt { owner: ElicitationOwner::Session(session), .. },
                ..
            })
            | EngineLiveNotification::ElicitationSettled { owner: ElicitationOwner::Session(session), .. } => session,
            _ => return Some(said),
        };
        if sessions.contains_key(session) {
            // A run works in a folder this host named, so the engine's word for it is never one it cannot read.
            return match said {
                EngineLiveNotification::ElicitationAsked(EngineElicitation { directory: Ok(directory), .. }) => {
                    Some(EngineLiveNotification::ElicitationsRequired { directory })
                }
                _ => None,
            };
        }
        let is_certain = sessions.is_empty() || is_prompted(session);
        Some(match said {
            EngineLiveNotification::ApprovalAsked(asked) if !is_certain => {
                EngineLiveNotification::HistoryRequired { session: asked.session }
            }
            EngineLiveNotification::ElicitationAsked(EngineElicitation { directory: Ok(directory), .. })
                if !is_certain =>
            {
                EngineLiveNotification::ElicitationsRequired { directory }
            }
            said => said,
        })
    }

    /// Whether `session`, which works in `directory`, is one or works for one, as the engine has it, which is asked for
    /// its `lineage`. While it does not say, nobody knows whose what the session asks is.
    pub fn is_of_one(
        &self,
        session: &SessionId,
        directory: Option<&CanonicalDirectory>,
        lineage: impl FnOnce(&CanonicalDirectory) -> Lineage,
    ) -> Result<bool, EngineReadError> {
        // Not held while the engine is asked.
        let sessions = lock(&self.sessions).clone();
        let is_one = |session: &SessionId| sessions.contains_key(session);
        let asked = directory.filter(|_| !sessions.is_empty() && !is_one(session));
        let works_for = asked.map(lineage).transpose()?.flatten();
        Ok(is_one(session) || works_for.is_some_and(|all| all.iter().any(is_one)))
    }

    /// Those of `lines` that are none of them and work for none.
    pub fn without_theirs(&self, lines: Vec<SessionLine>) -> Vec<SessionLine> {
        let sessions = lock(&self.sessions);
        let is_theirs = |line: &SessionLine| {
            let works_for = line.line.iter().map(|helper| &helper.works_for);
            std::iter::once(&line.session).chain(works_for).any(|session| sessions.contains_key(session))
        };
        lines.into_iter().filter(|line| !is_theirs(line)).collect()
    }

    /// Takes `question` back, once however often it is heard of: `settle` tells the engine that asks it. Where the engine
    /// may not have heard that, it is told again only while the question is among those that are `waiting` there. One that
    /// is not known to be over then is due again with the next look at its folder.
    pub fn take_back(
        &self,
        question: UnattendedQuestion,
        settle: impl Fn(&ElicitationReply) -> Result<(), ControlFailure>,
        waiting: impl Fn() -> Result<Vec<EngineElicitation>, EngineReadError>,
    ) {
        {
            let mut taken_back = lock(&self.taken_back);
            // The questions of an engine are gone with it.
            taken_back.retain(|(generation, ..)| *generation >= question.0);
            if !taken_back.insert(question.clone()) {
                return;
            }
        }
        let (_, session, id) = &question;
        let reply = ElicitationReply {
            id: id.clone(),
            owner: ElicitationOwner::Session(session.clone()),
            resolution: ElicitationResolution::Cancelled { message: None },
        };
        for _ in 0..TAKE_BACK_ATTEMPTS {
            match settle(&reply) {
                // One that was refused would be again.
                Ok(()) | Err(ControlFailure::Refused | ControlFailure::Busy) => return,
                Err(ControlFailure::EngineOffline) => break,
                Err(ControlFailure::Unconfirmed) => {}
            }
            let Ok(waiting) = waiting() else { break };
            if !waiting.iter().any(|asked| asked.prompt.id == *id) {
                return;
            }
        }
        lock(&self.taken_back).remove(&question);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const FIRST: EngineGeneration = EngineGeneration::new(1);

    fn session(id: &str) -> SessionId {
        SessionId::new(id).unwrap()
    }

    fn folder() -> CanonicalDirectory {
        CanonicalDirectory::new("/work").unwrap()
    }

    fn runs(ids: &[&str]) -> UnattendedRuns {
        let runs = UnattendedRuns::default();
        runs.are(ids.iter().map(|id| (session(id), None)).collect());
        runs
    }

    /// The question `form_1` of `asker`.
    fn asked(asker: &str) -> EngineElicitation {
        let id = ElicitationRequestId::new("form_1").unwrap();
        let owner = ElicitationOwner::Session(session(asker));
        let prompt = ElicitationPrompt { id, owner, title: String::new(), fields: Vec::new() };
        EngineElicitation { prompt, is_of_connector: true, directory: Ok(folder()) }
    }

    /// Red where a question of a run gets to a window, which would ask the user about something they never see, or where
    /// one of a session that may work for a run does before the engine told whose it is.
    #[test]
    fn the_windows_hear_nothing_of_a_run_and_look_first_where_it_may_be_one() {
        let hears = |runs: &UnattendedRuns, asker: &str, is_prompted: bool| {
            runs.for_the_windows(EngineLiveNotification::ElicitationAsked(asked(asker)), |_| is_prompted)
        };
        let itself = |asker| Some(EngineLiveNotification::ElicitationAsked(asked(asker)));
        let look = || Some(EngineLiveNotification::ElicitationsRequired { directory: folder() });
        let runs = runs(&["ses_run"]);
        assert_eq!(hears(&runs, "ses_run", true), look(), "it is due to be taken back");
        assert_eq!((hears(&runs, "ses_other", false), hears(&runs, "ses_other", true)), (look(), itself("ses_other")));
        assert_eq!(hears(&UnattendedRuns::default(), "ses_other", false), itself("ses_other"), "there is no run");
        let required = |id: &str| EngineLiveNotification::HistoryRequired { session: session(id) };
        assert_eq!(runs.for_the_windows(required("ses_run"), |_| true), None);
        assert_eq!(runs.for_the_windows(required("ses_other"), |_| false), Some(required("ses_other")));
    }

    /// Red where only the session itself counts: what a helper of a run asks would wait for a user who is not there.
    #[test]
    fn what_works_for_a_run_is_of_that_run_and_unknown_while_the_engine_does_not_say() {
        let runs = runs(&["ses_run"]);
        let line = || Ok(Some(["ses_helper", "ses_run"].map(session).to_vec()));
        assert_eq!(runs.is_of_one(&session("ses_helper"), Some(&folder()), |_| line()), Ok(true));
        let own = |_: &CanonicalDirectory| Ok(Some(vec![session("ses_own")]));
        assert_eq!(runs.is_of_one(&session("ses_own"), Some(&folder()), own), Ok(false));
        let silent = |_: &CanonicalDirectory| Err(EngineReadError::Refused);
        assert_eq!(runs.is_of_one(&session("ses_helper"), Some(&folder()), silent), Err(EngineReadError::Refused));
        assert_eq!(runs.is_of_one(&session("ses_run"), Some(&folder()), silent), Ok(true), "nobody has to be asked");
        let works_for = |helper: &str, of: &str| SessionLine {
            session: session(helper),
            line: vec![Helper { session: session(helper), works_for: session(of), title: None }],
            runs: true,
        };
        let lines = runs.without_theirs(vec![works_for("ses_helper", "ses_run"), works_for("ses_mine", "ses_own")]);
        assert_eq!(lines, [works_for("ses_mine", "ses_own")]);
    }

    /// Red where it is told again whatever the engine says, or never again: the turn of the run would wait for an answer.
    #[test]
    fn a_question_of_a_run_is_taken_back_once_and_again_only_while_the_engine_still_names_it() {
        let question = |engine| (engine, session("ses_run"), ElicitationRequestId::new("form_1").unwrap());
        let told = Cell::new(0);
        let settles = |said: Result<(), ControlFailure>| {
            let told = &told;
            move |_: &ElicitationReply| {
                told.set(told.get() + 1);
                said
            }
        };
        let (names, none) = (|| Ok(vec![asked("ses_run")]), || Ok(Vec::new()));
        let runs = runs(&["ses_run"]);
        runs.take_back(question(FIRST), settles(Err(ControlFailure::Unconfirmed)), names);
        assert_eq!(told.take(), TAKE_BACK_ATTEMPTS);
        runs.take_back(question(FIRST), settles(Err(ControlFailure::EngineOffline)), names);
        assert_eq!(told.take(), 1, "it was due again, and is so once more");
        runs.take_back(question(FIRST), settles(Err(ControlFailure::Unconfirmed)), none);
        assert_eq!(told.take(), 1, "it is over");
        runs.take_back(question(FIRST), settles(Ok(())), names);
        assert_eq!(told.take(), 0, "however often it is heard of");
        runs.take_back(question(EngineGeneration::new(2)), settles(Ok(())), names);
        assert_eq!(told.take(), 1, "the next engine asks one of its own");
    }
}
