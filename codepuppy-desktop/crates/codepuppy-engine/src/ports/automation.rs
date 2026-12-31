//! Two-phase admission of automation runs. The staged prompt is found again by its minted message
//! id: in the inbox while it waits, as a message once the engine took it. Its turn is over at an idle
//! mark after it, once nothing the turn left in the background can wake the session again: each such
//! wake goes on with the same turn and ends it with an idle mark of its own. The turn of an engine that
//! was gone before it was done has none, and is over as well.

use codepuppy_automation::{
    AUTOMATIC_AGENT, AutomationEnginePort, EngineRefusal, Question, StageRequest, StagedProbe, TurnOutcome,
};
use codepuppy_contracts::entities::{
    CanonicalDirectory, MessageId, PartId, PreviewResourceRef, SessionId, StagedPromptRef, TurnId,
};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};
use codepuppy_contracts::session::PromptDelivery;
use serde_json::{Value, json};

use super::{Effect, Located, PromptRefusal, SessionRefusal, model_body};
use crate::client::{EngineRequest, ExchangeFailure, NotSentReason};
use crate::connection::EngineConnectionHandle;
use crate::connection::history::{
    Background, EngineReadError, read_active, read_background, read_info, read_messages, was_cut_off,
};
use crate::session_shapes::{delivery_name, delivery_of, text};

/// Marks a prompt as the start of an automation run, and the session it runs in; the desktop's session
/// list and the engine's extension read it (docs/specs/desktop-execution-feedback/design.md).
pub(crate) const RUN_METADATA_KEY: &str = "codepuppyAutomationRunId";
/// Marks a prompt the engine sent itself to go on.
const CONTINUE_METADATA_KEY: &str = "codepuppyContinue";
/// Messages read per page when a turn is looked for; an automation's own turn is recent.
const PAGE: &str = "50";
const MAX_PAGES: usize = 1_000;
/// What the session of a question is called while it is there: the engine has no model name one that has a
/// name.
const QUESTION_TITLE: &str = "自动化解析（临时）";
/// The error a provider's content filter ends a turn with.
const CONTENT_FILTER: &str = "provider.content-filter";

impl From<PromptRefusal> for EngineRefusal {
    fn from(refusal: PromptRefusal) -> Self {
        match refusal {
            PromptRefusal::SessionNotFound => Self::SessionNotFound,
            PromptRefusal::Invalid => Self::InvalidRequest,
            PromptRefusal::Conflict | PromptRefusal::Offline => Self::Conflict,
        }
    }
}

/// The outcome of a steering, cancelling or interrupting request.
fn settle(effect: Effect, message: &MessageId) -> Result<(), MutationFailure<EngineRefusal>> {
    match effect {
        Effect::Done(_) => Ok(()),
        Effect::Refused { status: 404, .. } => Err(MutationFailure::definite(EngineRefusal::SessionNotFound)),
        Effect::Refused { status: 409, .. } => Err(MutationFailure::definite(EngineRefusal::Conflict)),
        Effect::Refused { .. } | Effect::NotSent(NotSentReason::Unencodable) => {
            Err(MutationFailure::definite(EngineRefusal::InvalidRequest))
        }
        Effect::NotSent(_) => Err(MutationFailure::definite(EngineRefusal::Conflict)),
        Effect::Unconfirmed(cause) => Err(ambiguous(message, cause)),
    }
}

fn ambiguous(message: &MessageId, cause: AmbiguousCause) -> MutationFailure<EngineRefusal> {
    MutationFailure::Ambiguous { correlation_id: message.as_str().to_owned(), cause }
}

const fn read_cause(error: EngineReadError) -> AmbiguousCause {
    match error {
        EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(cause)) => cause,
        EngineReadError::Unavailable(ExchangeFailure::NotSent(_)) => AmbiguousCause::Transport,
        EngineReadError::SessionNotFound
        | EngineReadError::Refused
        | EngineReadError::Malformed
        | EngineReadError::Opening => AmbiguousCause::ServerError,
    }
}

/// The report of a finished turn: the last text of its newest answer. One without a text names the `prompt`.
fn report_of(answer: Option<&Value>, prompt: &MessageId) -> Result<PreviewResourceRef, EngineReadError> {
    let texts = answer.map(texts_of).transpose()?.unwrap_or_default();
    let id = match answer.filter(|_| !texts.is_empty()) {
        Some(answer) => text(answer, "id").ok_or(EngineReadError::Malformed)?,
        None => prompt.as_str(),
    };
    let part = format!("{id}:text:{}", texts.len().saturating_sub(1));
    Ok(PreviewResourceRef::RichBlock {
        message_id: MessageId::new(id).map_err(|_| EngineReadError::Malformed)?,
        part_id: PartId::new(part).map_err(|_| EngineReadError::Malformed)?,
    })
}

/// The texts of an answer (`Session.Message.Assistant`). A body that shows a part of it only does not say them.
fn texts_of(answer: &Value) -> Result<Vec<&str>, EngineReadError> {
    let content = answer.get("content").and_then(Value::as_array).ok_or(EngineReadError::Malformed)?;
    let texts = content.iter().filter_map(|part| match text(part, "type") {
        Some("text") => Some(text(part, "text").ok_or(EngineReadError::Malformed)),
        Some(_) => None,
        None => Some(Err(EngineReadError::Malformed)),
    });
    texts.collect()
}

/// What of a session can still go on with a turn that has an idle mark.
#[derive(Clone, Copy)]
struct AtWork {
    /// Work it left in the background runs.
    background: bool,
    /// The engine runs the session now, or is about to.
    session: bool,
}

/// Whether a message is what a person sent. The engine's own note to go on is none.
fn from_a_person(message: &Value) -> bool {
    let own = message.get("metadata").and_then(|metadata| metadata.get(CONTINUE_METADATA_KEY));
    text(message, "type") == Some("user") && own.and_then(Value::as_bool) != Some(true)
}

/// The turn `message` opened, from its messages newest first; `None` when they do not reach it. It
/// goes to the next thing a person sent and ended the way its last idle mark says. A person who
/// steered it before its first one is part of it.
fn turn_probe(
    newest_first: &[Value],
    message: &MessageId,
    at_work: AtWork,
) -> Result<Option<StagedProbe>, EngineReadError> {
    let opened = newest_first.iter().position(|entry| text(entry, "id") == Some(message.as_str()));
    let Some(opened) = opened else { return Ok(None) };
    let after = || newest_first.iter().take(opened).rev();
    let turn = TurnId::new(message.as_str()).map_err(|_| EngineReadError::Malformed)?;
    let is_idle = |entry: &Value| text(entry, "type") == Some("idle");
    let next = after().position(from_a_person);
    let own = next.unwrap_or(opened);
    let last = after().take(own).enumerate().rfind(|(_, entry)| is_idle(entry)).map(|(at, _)| at);
    // What runs in a session a person went on with may be the later turn.
    let goes_on = at_work.background || (at_work.session && next.is_none());
    let ended = last.or_else(|| after().position(is_idle)).filter(|_| !goes_on);
    let Some((ended, idle)) = ended.and_then(|at| Some((at, after().nth(at)?))) else {
        return Ok(Some(StagedProbe::Running { turn }));
    };
    let answer = after().take(ended).rfind(|entry| text(entry, "type") == Some("assistant"));
    let outcome = match text(idle, "outcome") {
        Some("succeeded") => TurnOutcome::Completed { report: report_of(answer, message)? },
        Some("interrupted") => TurnOutcome::Cancelled,
        Some("failed") => {
            let error = idle.get("error").or_else(|| answer.and_then(|answer| answer.get("error")));
            match error.and_then(|error| text(error, "type")) {
                Some(CONTENT_FILTER) => TurnOutcome::BlockedByModeration,
                _ => TurnOutcome::Failed,
            }
        }
        // `Session.Message.Idle` always says one of the three.
        _ => return Err(EngineReadError::Malformed),
    };
    Ok(Some(StagedProbe::Finished { turn, outcome }))
}

impl EngineConnectionHandle {
    /// Creates the session a run nobody attends works in: in `project`, or where the engine starts its own.
    fn create_run_session(
        &self,
        staged: &StagedPromptRef,
        project: Option<&CanonicalDirectory>,
        more: &[(&str, Value)],
    ) -> Result<(), MutationFailure<EngineRefusal>> {
        let directory = project.or_else(|| self.default_directory());
        let directory = directory.map(|directory| self.directories().to_engine(directory)).transpose();
        let directory = directory.map_err(|_| MutationFailure::definite(EngineRefusal::InvalidRequest))?;
        let run = Some(staged.run_id.as_str());
        let created = self.create_session_with(&staged.session_id, directory.as_deref(), run, more);
        created.map(|_| ()).map_err(|refusal| {
            MutationFailure::definite(match refusal {
                SessionRefusal::Invalid => EngineRefusal::InvalidRequest,
                SessionRefusal::Missing | SessionRefusal::Unavailable | SessionRefusal::Unanswered(_) => {
                    EngineRefusal::Conflict
                }
            })
        })
    }

    fn post_run_prompt(&self, staged: &StagedPromptRef, body: &Value) -> Result<(), MutationFailure<EngineRefusal>> {
        self.post_prompt(&staged.session_id, body).map_err(|failure| match failure {
            MutationFailure::Definite { error } => MutationFailure::definite(error.into()),
            MutationFailure::Ambiguous { correlation_id, cause } => {
                MutationFailure::Ambiguous { correlation_id, cause }
            }
        })
    }

    /// Where the turn of a delivered prompt stands. What runs is read before the messages: work that
    /// ends in the background wakes the session before it leaves the list of running jobs, and a
    /// session that has come to rest wrote its idle mark before. A stopped run waits for neither.
    fn read_turn(&self, staged: &StagedPromptRef) -> Result<StagedProbe, EngineReadError> {
        let session = &staged.session_id;
        let background =
            if self.was_stopped(&staged.message_id) { Background::default() } else { read_background(self, session)? };
        let at_work = AtWork { background: background.runs, session: read_active(self, session)? };
        let mut messages = Vec::new();
        let mut cursor = None;
        for _ in 0..MAX_PAGES {
            let (page, next) = read_messages(self, session, PAGE, cursor.as_deref())?;
            messages.extend(page);
            match turn_probe(&messages, &staged.message_id, at_work)? {
                Some(StagedProbe::Running { turn }) if self.is_left_open(session, at_work) => {
                    return Ok(StagedProbe::Finished { turn, outcome: TurnOutcome::CutOff });
                }
                // It went idle to wait for what will not come.
                Some(StagedProbe::Finished { turn, outcome: TurnOutcome::Completed { .. } })
                    if background.is_cut_off =>
                {
                    return Ok(StagedProbe::Finished { turn, outcome: TurnOutcome::CutOff });
                }
                Some(probe) => return Ok(probe),
                None => {}
            }
            cursor = next;
            if cursor.is_none() {
                // It was a message a moment ago. Whether a revert took it back is what the next look finds out.
                break;
            }
        }
        Err(EngineReadError::Refused)
    }

    /// Whether the engine that ran the last turn of `session` is gone. Unread, the next probe asks again.
    fn is_left_open(&self, session: &SessionId, at_work: AtWork) -> bool {
        let is_quiet = !at_work.background && !at_work.session;
        is_quiet && read_info(self, session).and_then(|info| was_cut_off(self, session, &info)) == Ok(true)
    }

    /// The last text of the answer that `message` of the session of `staged` is. It had one as its turn was over, so a
    /// body without it is one that could not be read. A turn has none (`None`) when a second look at it finds none
    /// either, or when it was taken back or its chat deleted.
    fn read_answer(&self, staged: &StagedPromptRef, message: &MessageId) -> Result<Option<String>, EngineReadError> {
        let is_answer = *message != staged.message_id;
        let mut cursor = None;
        for _ in 0..if is_answer { MAX_PAGES } else { 0 } {
            let (page, next) = match read_messages(self, &staged.session_id, PAGE, cursor.as_deref()) {
                Err(EngineReadError::SessionNotFound) => return Ok(None),
                read => read?,
            };
            if let Some(answer) = page.iter().find(|entry| text(entry, "id") == Some(message.as_str())) {
                let last = texts_of(answer)?.last().map(|text| (*text).to_owned());
                return last.map(Some).ok_or(EngineReadError::Malformed);
            }
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }
        match self.probe(staged) {
            StagedProbe::Absent => Ok(None),
            StagedProbe::Finished { outcome: TurnOutcome::Completed { report }, .. }
                if !is_answer && names_answer(&report) == Some(message) =>
            {
                Ok(None)
            }
            _ => Err(EngineReadError::Malformed),
        }
    }
}

const fn names_answer(report: &PreviewResourceRef) -> Option<&MessageId> {
    match report {
        PreviewResourceRef::RichBlock { message_id, .. } => Some(message_id),
        _ => None,
    }
}

impl AutomationEnginePort for EngineConnectionHandle {
    fn stage(&self, request: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
        let staged = &request.staged;
        // The run minted its session's id, and a repeated create returns the same session. Everything the
        // engine does for a session it does in the folder that was named here.
        let model = request.model.as_ref().map(|model| ("model", model_body(model)));
        self.create_run_session(staged, request.workspace_directory.as_ref(), model.as_slice())?;
        let body = json!({
            "id": staged.message_id.as_str(),
            "text": request.prompt,
            "delivery": delivery_name(request.delivery),
            "resume": request.resume,
            "metadata": { RUN_METADATA_KEY: staged.run_id.as_str() },
            // The engine goes by the agent of the session; this one says that the prompt is for no other.
            "agent": AUTOMATIC_AGENT,
        });
        self.post_run_prompt(staged, &body)
    }

    fn ask(&self, question: &Question) -> Result<(), MutationFailure<EngineRefusal>> {
        let staged = &question.staged;
        // Its answer is all that is wanted of it: it reads a text of the user and does nothing.
        let nothing = json!([{ "action": "*", "resource": "*", "effect": "deny" }]);
        let mut more = vec![("title", json!(QUESTION_TITLE)), ("permissions", nothing)];
        if let Some(model) = &question.model {
            more.push(("model", model_body(model)));
        }
        self.create_run_session(staged, question.workspace_directory.as_ref(), &more)?;
        let body = json!({
            "id": staged.message_id.as_str(),
            "text": question.text,
            "metadata": { RUN_METADATA_KEY: staged.run_id.as_str() },
            "agent": AUTOMATIC_AGENT,
        });
        self.post_run_prompt(staged, &body)
    }

    fn remove(&self, staged: &StagedPromptRef) -> bool {
        let request = EngineRequest::delete(&["api", "session", staged.session_id.as_str()]);
        matches!(self.effect(&request), Effect::Done(_) | Effect::Refused { status: 404, .. })
    }

    fn steer(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        let message = &staged.message_id;
        settle(self.set_delivery(&staged.session_id, message.as_str(), PromptDelivery::Steer), message)
    }

    fn cancel(&self, staged: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
        let message = &staged.message_id;
        settle(self.cancel_item(&staged.session_id, message.as_str()), message)?;
        self.run_was_stopped(message);
        // The engine accepts withdrawing an item it already took, so what is left decides.
        match self.probe(staged) {
            StagedProbe::Absent | StagedProbe::Finished { .. } => Ok(()),
            StagedProbe::Running { .. } => settle(self.stop_work(&staged.session_id), message),
            StagedProbe::Pending { .. } => Err(MutationFailure::definite(EngineRefusal::Conflict)),
            StagedProbe::Unreachable { cause } => Err(ambiguous(message, cause)),
        }
    }

    fn probe(&self, staged: &StagedPromptRef) -> StagedProbe {
        let found = self.locate(&staged.session_id, &staged.message_id).and_then(|located| match located {
            Located::Absent | Located::NoSession => Ok(StagedProbe::Absent),
            Located::Queued(item) => {
                let delivery = delivery_of(&item).ok_or(EngineReadError::Malformed)?;
                Ok(StagedProbe::Pending { delivery })
            }
            Located::Message => self.read_turn(staged),
        });
        match found {
            Ok(probe) => probe,
            Err(EngineReadError::SessionNotFound) => StagedProbe::Absent,
            Err(error) => StagedProbe::Unreachable { cause: read_cause(error) },
        }
    }

    fn report_text(
        &self,
        staged: &StagedPromptRef,
        report: &PreviewResourceRef,
    ) -> Result<Option<String>, AmbiguousCause> {
        let Some(message) = names_answer(report) else { return Ok(None) };
        self.read_answer(staged, message).map_err(read_cause)
    }
}
