//! The domains' engine ports on a connection (design §6.7). One rule holds for every request with
//! an effect: it is written at most once. A refusal the engine stated is definite, as is a request
//! that never left; anything else is ambiguous and is only ever looked up, never sent again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_automation::AUTOMATIC_AGENT;
use codepuppy_contracts::entities::{ApprovalRequestId, CanonicalDirectory, InboxItemId, MessageId, SessionId};
use codepuppy_contracts::layout::ResolvedDataLayout;
use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::TimestampedIdMint;
use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, MutationFailure};
use codepuppy_contracts::session::{
    DefiniteSendError, ElicitationOwner, ElicitationResolution, PromptAdmission, PromptDelivery, PromptPartSnapshotV1,
    PromptSubmissionSnapshot, SendFailure,
};
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_permissions::{ApprovalReplyPort, DomainError as PermissionError};
use codepuppy_session::composer::{ENGINE_AGENT, is_prompt_of};
use codepuppy_session::prompt::{agent_of_tier, agent_to_select};
use codepuppy_session::{
    CallKind, CallsUnread, ControlFailure, ElicitationReply, EngineControl, EngineControlPort, MadeKind,
    PromptReconcilePort, PromptTransportPort, ReconcileOutcome, SendNow, SentCommand, SlashCall,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::attached;
use crate::catalog::{LiveModelsFileAdapter, RegistersFor};
use crate::client::wire::lock;
use crate::client::{EngineRequest, EngineResponse, ExchangeFailure, NotSentReason};
use crate::connection::directories::same_directory;
use crate::connection::history::{
    EngineReadError, Lineage, find_in_folder, read, read_back_to, read_helpers, read_helpers_at_work, read_inbox,
    read_info, read_last_few,
};
use crate::connection::left_work::next_of_user;
use crate::connection::{ConnectionPhase, EngineConnectionHandle};
use crate::session_shapes::{GOES_ON, delivery_name, text};

mod automation;

/// How long a turn that was stopped may take to end.
const ENDS_WITHIN: Duration = Duration::from_secs(10);
const ENDS_POLL: Duration = Duration::from_millis(25);

/// How the engine names a command that ended with an error, which it states with the status of its own failures
/// (`packages/protocol/src/errors.ts`).
const COMMAND_FAILED: &str = "CommandExecutionError";
/// The messages a command makes and their types.
const COMMAND_MAKES: [(MadeKind, &str); 2] = [(MadeKind::Said, "user"), (MadeKind::Notice, "synthetic")];

pub(crate) use self::automation::RUN_METADATA_KEY;

/// What became of one request with an effect.
#[derive(Debug)]
enum Effect {
    Done(EngineResponse),
    /// The engine said no; `tag` names its reason.
    Refused {
        status: u16,
        tag: Option<String>,
    },
    /// Nothing left this side.
    NotSent(NotSentReason),
    Unconfirmed(AmbiguousCause),
}

impl Effect {
    fn session_missing(status: u16, tag: Option<&str>) -> bool {
        status == 404 && tag == Some("SessionNotFoundError")
    }

    /// Whether the engine said that a question waits no longer: it has none under that id, its session is
    /// gone, or somebody settled it.
    fn question_over(status: u16, tag: Option<&str>) -> bool {
        Self::session_missing(status, tag)
            || matches!((status, tag), (404, Some("FormNotFoundError")) | (409, Some("FormAlreadySettledError")))
    }

    /// The effect that was not tried because the engine did not say what there is to do.
    const fn unread(error: EngineReadError) -> Self {
        match error {
            EngineReadError::Unavailable(ExchangeFailure::NotSent(reason)) => Self::NotSent(reason),
            EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(cause)) => Self::Unconfirmed(cause),
            EngineReadError::SessionNotFound => Self::Refused { status: 404, tag: None },
            _ => Self::Refused { status: 0, tag: None },
        }
    }

    /// What it means for a control, whose answer has nothing to say but that it was done.
    fn controlled(self) -> Result<(), ControlFailure> {
        match self {
            Self::Done(_) => Ok(()),
            Self::Refused { status: 409, tag: Some(tag) } if tag == "SessionBusyError" => Err(ControlFailure::Busy),
            Self::Refused { .. } | Self::NotSent(NotSentReason::Unencodable) => Err(ControlFailure::Refused),
            Self::NotSent(_) => Err(ControlFailure::EngineOffline),
            Self::Unconfirmed(_) => Err(ControlFailure::Unconfirmed),
        }
    }
}

/// A queued or delivered prompt, found by its id.
enum Located {
    /// It is a message of the session.
    Message,
    /// It waits in the inbox.
    Queued(Value),
    Absent,
}

/// Why a session cannot take a prompt. Nothing was sent to it.
enum SessionRefusal {
    /// It existed and is gone.
    Missing,
    /// The engine or this side refused its directory or id, or it lies in another directory.
    Invalid,
    /// It could not be established whether it exists.
    Unavailable,
    /// The engine was asked for it and never answered.
    Unanswered(AmbiguousCause),
}

/// Whether `entry` is the message `message` of `session`: the engine names both, and an answer that
/// names neither came from something else.
fn names(entry: &Value, session: &SessionId, message: &MessageId) -> bool {
    let of_session = |key| entry.get(key).is_none_or(|named| named.as_str() == Some(session.as_str()));
    text(entry, "id") == Some(message.as_str()) && of_session("sessionID") && of_session("sessionId")
}

/// `model` as the engine takes it for a session.
fn model_body(model: &EngineModelRef) -> Value {
    json!({ "id": model.model_id.as_str(), "providerID": model.provider_id.as_str() })
}

impl EngineConnectionHandle {
    /// Sends a request with an effect, once.
    fn effect(&self, request: &EngineRequest) -> Effect {
        match self.send(request) {
            Ok(answer) if answer.is_success() => Effect::Done(answer),
            Ok(answer) if answer.is_client_error() || answer.error_tag().as_deref() == Some(COMMAND_FAILED) => {
                Effect::Refused { status: answer.status, tag: answer.error_tag() }
            }
            Ok(_) => Effect::Unconfirmed(AmbiguousCause::ServerError),
            Err(ExchangeFailure::NotSent(reason)) => Effect::NotSent(reason),
            Err(ExchangeFailure::Unconfirmed(cause)) => Effect::Unconfirmed(cause),
        }
    }

    /// Looks a prompt up without any effect. It moves from the inbox to the messages, so the
    /// messages are read again after an inbox that does not have it.
    fn locate(&self, session: &SessionId, message: &MessageId) -> Result<Located, EngineReadError> {
        let stored = || -> Result<bool, EngineReadError> {
            let request = EngineRequest::get(&["api", "session", session.as_str(), "message", message.as_str()]);
            let answer = self.send(&request).map_err(EngineReadError::Unavailable)?;
            match (answer.status, answer.error_tag().as_deref()) {
                (200, _) => {
                    let body = answer.json::<Value>();
                    let entry = body.as_ref().and_then(|body| body.get("data"));
                    let found = entry.is_some_and(|entry| names(entry, session, message));
                    if found { Ok(true) } else { Err(EngineReadError::Malformed) }
                }
                (404, Some("MessageNotFoundError")) => Ok(false),
                (404, Some("SessionNotFoundError")) => Err(EngineReadError::SessionNotFound),
                _ => Err(EngineReadError::Refused),
            }
        };
        let find = || {
            if stored()? {
                return Ok(Located::Message);
            }
            let inbox = read_inbox(self, session)?;
            if let Some(item) = inbox.into_iter().find(|item| text(item, "id") == Some(message.as_str())) {
                let found = names(&item, session, message);
                return if found { Ok(Located::Queued(item)) } else { Err(EngineReadError::Malformed) };
            }
            Ok(if stored()? { Located::Message } else { Located::Absent })
        };
        match find() {
            Err(EngineReadError::SessionNotFound) => Ok(Located::Absent),
            found => found,
        }
    }

    /// `session` and behind it the ones it works for, up to the one that works for none, as the engine has
    /// them now. `None` unless it names every one of them, each in `directory`; an error while it does not say. Waits for
    /// the engine.
    pub fn session_lineage(&self, session: &SessionId, directory: &CanonicalDirectory) -> Lineage {
        let Ok(directory) = self.directories().to_engine(directory) else { return Ok(None) };
        let sessions = self.sessions_up(session, &directory)?;
        Ok(sessions.map(|sessions| sessions.into_iter().map(|(session, _)| session).collect()))
    }

    /// The same with what the engine keeps about each.
    pub(crate) fn sessions_up(
        &self,
        session: &SessionId,
        directory: &str,
    ) -> Result<Option<Vec<(SessionId, Value)>>, EngineReadError> {
        let (mut sessions, mut next) = (Vec::new(), Some(session.clone()));
        while let Some(asked) = next {
            // A circle has no end that anybody could have declared.
            if sessions.iter().any(|(known, _)| *known == asked) {
                return Ok(None);
            }
            let info = match read_info(self, &asked) {
                Ok(info) => info,
                Err(EngineReadError::SessionNotFound) => return Ok(None),
                Err(unread) => return Err(unread),
            };
            let works_in = info.pointer("/location/directory").and_then(Value::as_str);
            let is_there = works_in.is_some_and(|works_in| same_directory(works_in, directory));
            if text(&info, "id") != Some(asked.as_str()) || !is_there {
                return Ok(None);
            }
            let parent = info.get("parentID").filter(|parent| !parent.is_null());
            let parent = parent.map(|parent| SessionId::new(parent.as_str().unwrap_or_default())).transpose();
            let Ok(parent) = parent else { return Ok(None) };
            next = parent;
            sessions.push((asked, info));
        }
        Ok(Some(sessions))
    }

    /// Whether `shell`, which `session` started in `directory`, still runs. `None` when the engine does not say
    /// (including 404 at another location, a transport error, or another session's shell).
    pub fn shell_runs(&self, session: &SessionId, directory: &CanonicalDirectory, shell: &str) -> Option<bool> {
        let request = EngineRequest::get(&["api", "shell", shell]).query("location[directory]", directory.as_str());
        let answer = self.send(&request).ok()?;
        let answer = answer.is_success().then(|| answer.json::<Value>()).flatten()?;
        let info = answer.get("data")?;
        if info.get("metadata").and_then(|metadata| text(metadata, "sessionID")) != Some(session.as_str()) {
            return None;
        }
        match text(info, "status") {
            Some("running") => Some(true),
            Some("exited" | "timeout" | "killed") => Some(false),
            _ => None,
        }
    }

    /// Creates a session under an id minted here, in a directory as the engine names it. The engine
    /// returns the existing one for an id it already has, so this can be repeated.
    /// An automation run says so in `run`, which keeps its session off the lists of conversations, and works
    /// as [`AUTOMATIC_AGENT`]: nobody is there to pick another, and the agent a user picked for new
    /// conversations is none of its business.
    fn create_session(
        &self,
        session: &SessionId,
        directory: Option<&str>,
        run: Option<&str>,
    ) -> Result<Value, SessionRefusal> {
        self.create_session_with(session, directory, run, &[])
    }

    /// [`Self::create_session`] with `more` members of what the engine takes for one.
    fn create_session_with(
        &self,
        session: &SessionId,
        directory: Option<&str>,
        run: Option<&str>,
        more: &[(&str, Value)],
    ) -> Result<Value, SessionRefusal> {
        let mut body = json!({ "id": session.as_str() });
        if let Some(directory) = directory {
            body["location"] = json!({ "directory": directory });
        }
        if let Some(run) = run {
            body["metadata"] = json!({ RUN_METADATA_KEY: run });
            body["agent"] = json!(AUTOMATIC_AGENT);
        }
        for (member, value) in more {
            body[*member] = value.clone();
        }
        match self.effect(&EngineRequest::post(&["api", "session"], &body)) {
            Effect::Done(answer) => {
                lock(self.projector()).saw_session(session);
                answer
                    .json::<Value>()
                    .and_then(|mut body| body.get_mut("data").map(Value::take))
                    .ok_or(SessionRefusal::Unavailable)
            }
            Effect::Refused { .. } | Effect::NotSent(NotSentReason::Unencodable) => Err(SessionRefusal::Invalid),
            Effect::NotSent(_) | Effect::Unconfirmed(_) => Err(SessionRefusal::Unavailable),
        }
    }

    /// The session a prompt goes to, created in `directory` when the engine never had it. A session
    /// it had and no longer has is not brought back empty, and one that works in another directory
    /// is refused: the prompt would act on files its author does not see.
    fn ensure_session(&self, session: &SessionId, directory: &str) -> Result<Value, SessionRefusal> {
        let info = match read(self, &EngineRequest::get(&["api", "session", session.as_str()])) {
            Ok(mut answer) => {
                lock(self.projector()).saw_session(session);
                answer.get_mut("data").map(Value::take).ok_or(SessionRefusal::Unavailable)?
            }
            Err(EngineReadError::SessionNotFound) if lock(self.projector()).has_seen(session) => {
                return Err(SessionRefusal::Missing);
            }
            Err(EngineReadError::SessionNotFound) => self.create_session(session, Some(directory), None)?,
            Err(EngineReadError::Refused) => return Err(SessionRefusal::Invalid),
            Err(EngineReadError::Unavailable(ExchangeFailure::Unconfirmed(cause))) => {
                return Err(SessionRefusal::Unanswered(cause));
            }
            Err(
                EngineReadError::Unavailable(ExchangeFailure::NotSent(_))
                | EngineReadError::Malformed
                | EngineReadError::Opening,
            ) => return Err(SessionRefusal::Unavailable),
        };
        // Sessions of an earlier version may carry no directory.
        let works_in = info.get("location").and_then(|location| text(location, "directory"));
        match works_in.filter(|works_in| !works_in.is_empty()) {
            Some(works_in) if !same_directory(works_in, directory) => Err(SessionRefusal::Invalid),
            _ => Ok(info),
        }
    }

    /// Puts the model and the agent of a submission in force, unless they are already. The agent comes last, for
    /// it says what the session may do: with a model that is refused nothing of that changes. Says whether the
    /// session got another agent.
    fn select(
        &self,
        session: &SessionId,
        info: &Value,
        submission: &PromptSubmissionSnapshot,
    ) -> Result<bool, DefiniteSendError> {
        let apply = |route: &str, body: Value| match self
            .effect(&EngineRequest::post(&["api", "session", session.as_str(), route], &body))
        {
            Effect::Done(_) => Ok(()),
            Effect::Refused { status, tag } if Effect::session_missing(status, tag.as_deref()) => {
                Err(DefiniteSendError::SessionNotFound)
            }
            // The prompt was not sent, whatever became of the selection.
            _ => Err(DefiniteSendError::SelectionFailed),
        };
        if let Some(model) = &submission.model {
            let mut wanted = model_body(model);
            if let Some(variant) = &submission.variant {
                wanted["variant"] = json!(variant.as_str());
            }
            if info.get("model") != Some(&wanted) {
                apply("model", json!({ "model": wanted }))?;
            }
        }
        let agent = agent_to_select(submission, text(info, "agent"));
        agent.map_or(Ok(()), |agent| apply("agent", json!({ "agent": agent })))?;
        Ok(agent.is_some())
    }

    /// The prompt `session` was given another agent for was refused: what goes on there goes on as before. Says
    /// nothing when that fails, for the next prompt looks at the agent again.
    fn take_back_agent(&self, session: &SessionId, info: &Value) {
        let before = json!({ "agent": text(info, "agent").unwrap_or(ENGINE_AGENT) });
        self.effect(&EngineRequest::post(&["api", "session", session.as_str(), "agent"], &before));
    }

    /// The prompt body: text parts follow the user's text, files keep their order. Of a `call` it has what is
    /// said to it, and waits its turn like every other one.
    fn prompt_body(
        &self,
        submission: &PromptSubmissionSnapshot,
        call: Option<&SlashCall<'_>>,
    ) -> Result<Value, DefiniteSendError> {
        let said = call.map_or(submission.text.as_str(), |call| call.said);
        let mut texts: Vec<&str> = Some(said).filter(|text| !text.is_empty()).into_iter().collect();
        let mut files = Vec::new();
        let mut agents = Vec::new();
        let mut goes_on = false;
        for part in &submission.parts {
            match part {
                PromptPartSnapshotV1::Text { text } => texts.push(text),
                PromptPartSnapshotV1::File { url, filename, .. } => {
                    // One the message mentions is the engine's to read.
                    if let Some(path) = attached::attached_at(part) {
                        let folder = Path::new(submission.directory.as_str());
                        let record = attached::record_of(&path, folder, &submission.message_id);
                        if let Some(record) = record.map_err(|_| DefiniteSendError::InvalidRequest)? {
                            files.push(record);
                            continue;
                        }
                    }
                    let uri = self.directories().url_to_engine(url).map_err(|_| DefiniteSendError::InvalidRequest)?;
                    let mut file = json!({ "uri": uri });
                    if let Some(name) = filename {
                        file["name"] = json!(name);
                    }
                    files.push(file);
                }
                PromptPartSnapshotV1::Agent { name, start, end, text } => {
                    let mut agent = json!({ "name": name });
                    // In what is said to a call the word stands elsewhere.
                    if call.is_none() {
                        agent["mention"] = json!({ "start": start, "end": end, "text": text });
                    }
                    agents.push(agent);
                }
                // By what it is it goes out.
                PromptPartSnapshotV1::Call { .. } => {}
                PromptPartSnapshotV1::GoesOn => goes_on = true,
            }
        }
        let mut body = json!({ "text": texts.join("\n"), "delivery": delivery_name(submission.delivery) });
        if goes_on {
            // The engine keeps it with the message, and the model does not see it.
            body["metadata"] = json!({ GOES_ON: true });
        }
        match call {
            Some(SlashCall { kind: CallKind::Command, name, .. }) => body["name"] = json!(name),
            Some(SlashCall { kind: CallKind::Skill, name, .. }) => body["skills"] = json!([{ "id": name }]),
            None => {}
        }
        if call.is_none_or(|call| call.kind == CallKind::Skill) {
            body["id"] = json!(submission.message_id.as_str());
        }
        for (field, items) in [("files", files), ("agents", agents)] {
            if !items.is_empty() {
                body[field] = Value::Array(items);
            }
        }
        Ok(body)
    }

    /// Posts one prompt and checks that the engine admitted exactly this one: the answer names its
    /// id, and for an id the engine already had it returns what it had, not what was sent.
    fn post_prompt(&self, session: &SessionId, body: &Value) -> Result<(), MutationFailure<PromptRefusal>> {
        #[derive(Deserialize)]
        struct Admitted {
            data: AdmittedItem,
        }
        #[derive(Deserialize)]
        struct AdmittedItem {
            id: String,
            payload: Value,
        }
        let id = text(body, "id").unwrap_or_default();
        let ambiguous = |cause| MutationFailure::Ambiguous { correlation_id: id.to_owned(), cause };
        match self.effect(&EngineRequest::post(&["api", "session", session.as_str(), "prompt"], body)) {
            Effect::Done(answer) => {
                let admitted = answer.json::<Admitted>().filter(|admitted| admitted.data.id == id);
                let admitted = admitted.ok_or_else(|| ambiguous(AmbiguousCause::ServerError))?;
                if text(&admitted.data.payload, "text") == text(body, "text") {
                    Ok(())
                } else {
                    Err(MutationFailure::definite(PromptRefusal::Conflict))
                }
            }
            Effect::Refused { status, tag } => Err(MutationFailure::definite(match (status, tag.as_deref()) {
                (404, Some("SessionNotFoundError")) => PromptRefusal::SessionNotFound,
                (409, _) => PromptRefusal::Conflict,
                _ => PromptRefusal::Invalid,
            })),
            Effect::NotSent(NotSentReason::Unencodable) => Err(MutationFailure::definite(PromptRefusal::Invalid)),
            Effect::NotSent(_) => Err(MutationFailure::definite(PromptRefusal::Offline)),
            Effect::Unconfirmed(cause) => Err(ambiguous(cause)),
        }
    }
}

impl EngineConnectionHandle {
    /// Has the engine run a command, once. It answers without a word of the message it made of it, and only once
    /// that is made: what the command runs before may take long, or wait for the user.
    fn run_command(
        &self,
        session: &SessionId,
        submission: &PromptSubmissionSnapshot,
        body: &Value,
    ) -> Result<(), MutationFailure<PromptRefusal>> {
        let request = EngineRequest::post(&["api", "session", session.as_str(), "command"], body);
        match self.effect(&request.lasting(submission.message_id.as_str())) {
            Effect::Done(_) => Ok(()),
            Effect::Refused { status, tag } if Effect::session_missing(status, tag.as_deref()) => {
                Err(MutationFailure::definite(PromptRefusal::SessionNotFound))
            }
            Effect::Refused { .. } | Effect::NotSent(NotSentReason::Unencodable) => {
                Err(MutationFailure::definite(PromptRefusal::Invalid))
            }
            Effect::NotSent(_) => Err(MutationFailure::definite(PromptRefusal::Offline)),
            Effect::Unconfirmed(cause) => {
                Err(MutationFailure::Ambiguous { correlation_id: submission.message_id.as_str().to_owned(), cause })
            }
        }
    }

    /// Whether the chat of `submission` has something now that `sent` made. A command makes a message of the
    /// user, a notice that names it, or a chat of a subagent under its own name. The prompts of this application
    /// are known by the form of their ids. What is there but can be of another command ([`SentCommand::has_made`])
    /// says nothing of this one, and not that it did nothing either. Nor does a chat that does not stand any more where it
    /// stood at the press ([`SentCommand::came_since`]).
    fn made_by(
        &self,
        submission: &PromptSubmissionSnapshot,
        sent: &SentCommand,
    ) -> Result<ReconcileOutcome, EngineReadError> {
        let Some(session) = &submission.session_id else { return Ok(ReconcileOutcome::Absent) };
        let is_notice = |entry: &Value| text(entry, "type") == Some("synthetic");
        let may_be = |entry: &Value| match text(entry, "type") {
            Some("user") => text(entry, "id").is_some_and(|id| !TimestampedIdMint::is_formed_here(id)),
            Some("synthetic") => {
                let said_of =
                    |entry: &Value| entry.get("metadata").and_then(|of| text(of, "source")).map(str::to_owned);
                let source = said_of(entry).or_else(|| said_of(entry.get("payload")?));
                source.as_deref() == Some(sent.name.as_str())
            }
            _ => false,
        };
        // Whether each of those that came since is its own.
        let its = |entry: &Value, names: bool| {
            let id = text(entry, "id").filter(|id| !sent.had(id))?;
            Some(sent.has_made(id, names))
        };
        let waits = read_inbox(self, session)?;
        let mut found: Vec<bool> =
            waits.iter().filter(|entry| may_be(entry)).filter_map(|entry| its(entry, is_notice(entry))).collect();
        for (kind, of_type) in COMMAND_MAKES {
            if found.contains(&true) {
                break;
            }
            let messages = read_back_to(self, session, of_type, sent.last.get(&kind).map(String::as_str))?;
            let id = |message| text(message, "id");
            let came = sent.came_since(kind, messages.iter().filter_map(id));
            let may_be: BTreeSet<_> = messages.iter().filter(|message| may_be(message)).filter_map(id).collect();
            found.extend(came.ids.into_iter().filter(|(id, _)| may_be.contains(id)).map(|(_, is_its)| is_its));
            // What is missing may have been its own.
            found.extend((!came.is_all).then_some(false));
        }
        if !found.contains(&true) {
            let mut helpers = read_helpers(self, session)?;
            helpers.retain(|helper| its(helper, true).is_some() && text(helper, "title").is_some());
            if !helpers.is_empty() {
                let folder = self.directories().to_engine(&submission.directory);
                let title = self.command_title(&folder.map_err(|_| EngineReadError::Refused)?, &sent.name)?;
                let is_called = |helper: &&Value| {
                    let known = text(helper, "title");
                    title.as_deref() == known || sent.name.rsplit(':').next() == known
                };
                found.extend(helpers.iter().filter(is_called).filter_map(|helper| its(helper, true)));
            }
        }
        Ok(match (found.contains(&true), found.is_empty()) {
            (true, _) => ReconcileOutcome::Accepted,
            (_, true) => ReconcileOutcome::Absent,
            _ => ReconcileOutcome::StillUnknown,
        })
    }

    /// Sends `submission` once, as the `call` it is or as it was written.
    fn admit(&self, submission: &PromptSubmissionSnapshot, call: Option<&SlashCall<'_>>) -> PromptAdmission {
        let is_command = call.is_some_and(|call| call.kind == CallKind::Command);
        let send = || -> Result<(), SendFailure> {
            let definite = |error| SendFailure::Definite { error };
            // Everything that can be refused here is refused before the first request.
            let session = submission.session_id.as_ref().ok_or(definite(DefiniteSendError::InvalidRequest))?;
            let directory = self.directories().to_engine(&submission.directory);
            let directory = directory.map_err(|_| definite(DefiniteSendError::InvalidRequest))?;
            let mut body = self.prompt_body(submission, call).map_err(definite)?;
            let info = self.ensure_session(session, &directory).map_err(|refusal| match refusal {
                SessionRefusal::Missing => definite(DefiniteSendError::SessionNotFound),
                SessionRefusal::Invalid => definite(DefiniteSendError::InvalidRequest),
                SessionRefusal::Unavailable => definite(DefiniteSendError::Conflict),
                // This attempt sent no prompt, but an earlier one under the same id may have been
                // admitted: calling it refused would forget that.
                SessionRefusal::Unanswered(cause) => {
                    SendFailure::Ambiguous { correlation_id: submission.message_id.as_str().to_owned(), cause }
                }
            })?;
            let is_switched = self.select(session, &info, submission).map_err(definite)?;
            // What it does not hear of now it is owed, which keeps no message back. One of the user that waits already goes
            // first.
            if let Some(waiting) = self.tell_of_left_work(session, &info).unwrap_or_default() {
                match next_of_user(&waiting) {
                    Some(first) => drop(self.set_delivery(session, first, PromptDelivery::Steer)),
                    None => body["delivery"] = json!(delivery_name(PromptDelivery::Steer)),
                }
            }
            let sent = if is_command {
                self.run_command(session, submission, &body)
            } else {
                self.post_prompt(session, &body)
            };
            sent.map_err(|failure| match failure {
                MutationFailure::Definite { error } => {
                    if is_switched {
                        self.take_back_agent(session, &info);
                    }
                    definite(error.into())
                }
                MutationFailure::Ambiguous { correlation_id, cause } => {
                    SendFailure::Ambiguous { correlation_id, cause }
                }
            })
        };
        match send() {
            Ok(()) => PromptAdmission::Admitted,
            Err(failure) => PromptAdmission::Rejected { failure },
        }
    }
}

/// Why a prompt was definitely not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptRefusal {
    SessionNotFound,
    Conflict,
    Invalid,
    /// The engine could not be reached, so nothing was sent.
    Offline,
}

impl From<PromptRefusal> for DefiniteSendError {
    fn from(refusal: PromptRefusal) -> Self {
        match refusal {
            PromptRefusal::SessionNotFound => Self::SessionNotFound,
            PromptRefusal::Invalid => Self::InvalidRequest,
            // The contract has no word for an engine that is away; the draft is kept either way.
            PromptRefusal::Conflict | PromptRefusal::Offline => Self::Conflict,
        }
    }
}

impl PromptTransportPort for EngineConnectionHandle {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.admit(submission, None)
    }

    fn called(
        &self,
        directory: &CanonicalDirectory,
        name: &str,
        picked: Option<CallKind>,
    ) -> Result<Option<CallKind>, CallsUnread> {
        let folder = self.directories().to_engine(directory).map_err(|_| CallsUnread)?;
        self.called_in(&folder, name, picked).map_err(|_| CallsUnread)
    }

    fn call(&self, submission: &PromptSubmissionSnapshot, call: &SlashCall<'_>) -> PromptAdmission {
        self.admit(submission, Some(call))
    }
}

impl PromptReconcilePort for EngineConnectionHandle {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        match self.locate(session, message) {
            Ok(Located::Message | Located::Queued(_)) => ReconcileOutcome::Accepted,
            Ok(Located::Absent) => ReconcileOutcome::Absent,
            Err(_) => ReconcileOutcome::StillUnknown,
        }
    }

    fn probe_queued(&self, session: &SessionId, message: &MessageId) -> codepuppy_session::QueuedProbe {
        match self.locate(session, message) {
            Ok(Located::Message) => codepuppy_session::QueuedProbe::Delivered,
            Ok(Located::Queued(_)) => codepuppy_session::QueuedProbe::StillQueued,
            Ok(Located::Absent) => codepuppy_session::QueuedProbe::Absent,
            Err(_) => codepuppy_session::QueuedProbe::StillUnknown,
        }
    }

    fn made_in_queue(&self, session: &SessionId) -> Option<Vec<(MessageId, bool)>> {
        let waits = match read_inbox(self, session) {
            Err(EngineReadError::SessionNotFound) => Vec::new(),
            waits => waits.ok()?,
        };
        let made = waits.iter().filter_map(|item| {
            let is_of_command = match text(item, "type")? {
                "user" => true,
                "compaction" => false,
                _ => return None,
            };
            let id = text(item, "id").filter(|id| !TimestampedIdMint::is_formed_here(id))?;
            Some((MessageId::new(id).ok()?, is_of_command))
        });
        Some(made.collect())
    }

    fn before_command(&self, submission: &PromptSubmissionSnapshot, name: &str) -> Option<SentCommand> {
        let ids = |entries: Vec<Value>| -> BTreeSet<String> {
            entries.iter().filter_map(|entry| text(entry, "id").map(str::to_owned)).collect()
        };
        let session = submission.session_id.as_ref()?;
        let chat = || -> Result<SentCommand, EngineReadError> {
            let mut messages = ids(read_inbox(self, session)?);
            let mut last = BTreeMap::new();
            for (kind, of_type) in COMMAND_MAKES {
                let few = read_last_few(self, session, of_type)?;
                if let Some(newest) = few.first() {
                    last.insert(kind, text(newest, "id").ok_or(EngineReadError::Malformed)?.to_owned());
                }
                messages.extend(ids(few));
            }
            let helpers = ids(read_helpers(self, session)?);
            Ok(SentCommand { name: name.to_owned(), messages, last, helpers, ..SentCommand::default() })
        };
        let command = match chat() {
            // It starts with this command.
            Err(EngineReadError::SessionNotFound) => SentCommand { name: name.to_owned(), ..SentCommand::default() },
            chat => chat.ok()?,
        };
        // Only the name of a prompt of a connector is parted like this.
        let folder = name.contains(':').then(|| self.directories().to_engine(&submission.directory).ok()).flatten();
        let by_connector = folder.is_some_and(|folder| is_prompt_of(name, &self.connectors_in(&folder)));
        Some(SentCommand { by_connector, ..command })
    }

    /// The engine ends what a request started as its connection ends, so a command that left nothing by now does
    /// so no more.
    fn probe_command(&self, submission: &PromptSubmissionSnapshot, sent: &SentCommand) -> ReconcileOutcome {
        match self.made_by(submission, sent) {
            Ok(found) => found,
            Err(EngineReadError::SessionNotFound) => ReconcileOutcome::Absent,
            Err(_) => ReconcileOutcome::StillUnknown,
        }
    }
}

impl EngineConnectionHandle {
    fn interrupt(&self, session: &SessionId) -> Effect {
        self.effect(&EngineRequest::post(&["api", "session", session.as_str(), "interrupt"], &json!({})))
    }

    /// Ends the turn of `session` and the work of its subagents, which go on after the turn that sent them out.
    fn stop_work(&self, session: &SessionId) -> Effect {
        match self.interrupt(session) {
            Effect::Done(done) => self.stop_helpers(session).err().unwrap_or(Effect::Done(done)),
            failure => failure,
        }
    }

    /// Ends the subagents that work for `session` and those that work for them. What else goes on in the
    /// background stays: the user stops an answer, not a server it started.
    ///
    /// The engine tells whoever a subagent worked for that it was ended, also when it is asked not to, and wakes
    /// them for that (`packages/core/src/session/execution/subagent-report.ts`). So the last ones end first, and
    /// the session is stopped right after each of its own: a turn that begins with nothing but such a word waits
    /// for that before it asks the model anything (`packages/ext/src/stopped-subagents.ts`).
    fn stop_helpers(&self, session: &SessionId) -> Result<(), Effect> {
        let done = |effect: Effect| if let Effect::Done(_) = effect { Ok(()) } else { Err(effect) };
        let until = Instant::now() + ENDS_WITHIN;
        let mut was_any = false;
        loop {
            let at_work = read_helpers_at_work(self, session).map_err(Effect::unread)?;
            if at_work.is_empty() {
                // One may have said its last word after the stop that followed its end.
                return if was_any { done(self.interrupt(session)) } else { Ok(()) };
            }
            if Instant::now() >= until {
                return Err(Effect::Unconfirmed(AmbiguousCause::Timeout));
            }
            was_any = true;
            for helper in at_work {
                let route = ["api", "experimental", "job", helper.session.as_str(), "cancel"];
                done(if helper.has_job {
                    self.effect(&EngineRequest::post(&route, &json!({})).query("quiet", "true"))
                } else {
                    self.interrupt(&helper.session)
                })?;
                if helper.is_direct {
                    done(self.interrupt(session))?;
                }
            }
            thread::sleep(ENDS_POLL);
        }
    }

    /// Ends the command that went out as `message`. The engine drops what one works on, or waits for, as its
    /// connection ends, and is told to stop the turn it may have begun by then.
    fn stop_command(&self, session: &SessionId, message: &MessageId) -> Effect {
        self.end(message.as_str());
        gone_is_done(self.stop_work(session))
    }

    /// Takes the session back to before `message`, sending the write ONCE. When the engine refuses with
    /// `SessionBusyError`, interrupts the running turn once and returns `ControlFailure::Busy` so
    /// `codepuppy-session` waits for the engine's turn-ended event instead of polling on a timer (I-46, T15).
    /// Its subagents are stopped before, or they would go on with what was taken back.
    fn revert(&self, session: &SessionId, message: &MessageId) -> Effect {
        if let Err(failure) = self.stop_helpers(session) {
            return failure;
        }
        let route = ["api", "session", session.as_str(), "revert", "stage"];
        let stage = EngineRequest::post(&route, &json!({ "messageID": message.as_str() }));
        let effect = self.effect(&stage);
        if matches!(&effect, Effect::Refused { tag: Some(tag), .. } if tag == "SessionBusyError") {
            // Stop the turn once so the engine reports when it ends; never repeat the write here.
            self.interrupt(session);
        }
        effect
    }

    /// Puts `agent` in force on `session` when it differs from the current one in `info`. Returns `Ok(true)` if
    /// the engine was switched, `Ok(false)` if it already had `agent`.
    fn switch_agent(&self, session: &SessionId, info: &Value, agent: Option<&str>) -> Result<bool, Effect> {
        let current = text(info, "agent");
        let Some(agent) = agent.filter(|agent| current != Some(*agent)) else {
            return Ok(false);
        };
        let route = ["api", "session", session.as_str(), "agent"];
        match self.effect(&EngineRequest::post(&route, &json!({ "agent": agent }))) {
            Effect::Done(_) => Ok(true),
            failure => Err(failure),
        }
    }

    /// Sends a waiting message at once, in the tier it was asked for in. One that goes on waiting changes nothing.
    fn send_now(&self, SendNow { session, item, tier, is_chosen, .. }: &SendNow) -> Effect {
        let info = match self.info(session) {
            Ok(info) => info,
            Err(unread) => return unread,
        };
        let current = text(&info, "agent");
        // In a tier nobody changed it is worked on by whom it was sent to.
        let agent = tier.filter(|_| *is_chosen).and_then(|tier| agent_of_tier(tier, current));
        let is_switched = match self.switch_agent(session, &info, agent) {
            Ok(switched) => switched,
            Err(failure) => return failure,
        };
        // Whoever is told of what was left rests, so there is nothing to end, and the message goes out with that. What it
        // could not be told it is owed.
        let told = self.tell_of_left_work(session, &info).unwrap_or_default();
        let along = told.map(|_| self.set_delivery(session, item.as_str(), PromptDelivery::Steer));
        let sent = match along {
            Some(sent @ Effect::Done(_)) => sent,
            _ => self.go_on_with(session, item),
        };
        if is_switched && !matches!(sent, Effect::Done(_)) {
            self.take_back_agent(session, &info);
        }
        sent
    }

    /// Sums the chat up, first switching the session to `tier` when the engine is not already in that tier so
    /// neither compaction nor any queued follow-up runs under a wider tier than the one shown to the user.
    fn compact(&self, session: &SessionId, tier: Option<PermissionTier>) -> Effect {
        let info = match self.info(session) {
            Ok(info) => info,
            Err(unread) => return unread,
        };
        let current = text(&info, "agent");
        let agent = tier
            .filter(|want| PermissionTier::from_agent_name(current) != *want)
            .and_then(|want| agent_of_tier(want, current));
        let is_switched = match self.switch_agent(session, &info, agent) {
            Ok(switched) => switched,
            Err(failure) => return failure,
        };
        // What the chat is not told with one that waits, or while nobody knows whether one does, it hears with a later one.
        self.keep_left_turn(session, &info);
        let waiting = read_inbox(self, session).unwrap_or_default();
        let next = next_of_user(&waiting).filter(|_| matches!(self.tell_of_left_work(session, &info), Ok(Some(_))));
        let summed = self.effect(&EngineRequest::post(&["api", "session", session.as_str(), "compact"], &json!({})));
        if is_switched && !matches!(summed, Effect::Done(_)) {
            self.take_back_agent(session, &info);
        }
        if let (Some(next), Effect::Done(_)) = (next, &summed) {
            // The engine sums up before it takes up anything that steers.
            self.set_delivery(session, next, PromptDelivery::Steer);
        }
        summed
    }

    /// `session` as the engine describes it.
    fn info(&self, session: &SessionId) -> Result<Value, Effect> {
        let read = self.effect(&EngineRequest::get(&["api", "session", session.as_str()]));
        let Effect::Done(answer) = read else { return Err(read) };
        let info = answer.json::<Value>().and_then(|mut answer| answer.get_mut("data").map(Value::take));
        Ok(info.unwrap_or_default())
    }

    /// Ends what the session does and goes on with `item`. First the end: a turn that `item` began, or that took it
    /// in, would be ended with it. The engine refuses to change one that steers already or is in the chat by now,
    /// and both go on as it is, so its inbox says what became of `item`.
    fn go_on_with(&self, session: &SessionId, item: &InboxItemId) -> Effect {
        let route = ["api", "session", session.as_str(), "interrupt"];
        let ended = self.effect(&EngineRequest::post(&route, &json!({})).query("resume", "true"));
        if !matches!(ended, Effect::Done(_)) {
            return ended;
        }
        let steered = self.set_delivery(session, item.as_str(), PromptDelivery::Steer);
        let steers = |entry: &Value| text(entry, "delivery") == Some(delivery_name(PromptDelivery::Steer));
        let waits = |entry: &Value| text(entry, "id") == Some(item.as_str()) && !steers(entry);
        match &steered {
            Effect::Done(_) => steered,
            _ if read_inbox(self, session).is_ok_and(|waiting| !waiting.iter().any(waits)) => ended,
            _ => steered,
        }
    }

    fn set_delivery(&self, session: &SessionId, item: &str, delivery: PromptDelivery) -> Effect {
        let body = json!({ "delivery": delivery_name(delivery) });
        self.effect(&EngineRequest::patch(&["api", "session", session.as_str(), "inbox", item], &body))
    }

    fn rename(&self, session: &SessionId, name: &str) -> Effect {
        self.effect(&EngineRequest::patch(&["api", "session", session.as_str()], &json!({ "title": name })))
    }

    /// Deletes a chat, after its plugins have ended with it. One that is gone already is as deleted as it can be.
    fn delete(&self, session: &SessionId) -> Effect {
        self.ends_for_plugins(session);
        gone_is_done(self.effect(&EngineRequest::delete(&["api", "session", session.as_str()])))
    }

    /// Withdraws a queued item. With its session gone there is nothing left to withdraw.
    fn cancel_item(&self, session: &SessionId, item: &str) -> Effect {
        gone_is_done(self.effect(&EngineRequest::delete(&["api", "session", session.as_str(), "inbox", item])))
    }
}

/// `effect` of taking something away: with its session gone there is nothing left to take.
fn gone_is_done(effect: Effect) -> Effect {
    match effect {
        Effect::Refused { status, tag } if Effect::session_missing(status, tag.as_deref()) => {
            Effect::Done(EngineResponse { status: 204, body: Vec::new() })
        }
        effect => effect,
    }
}

impl EngineControlPort for EngineConnectionHandle {
    fn control(&self, request: &EngineControl) -> Result<(), ControlFailure> {
        let effect = match request {
            EngineControl::Interrupt { session, .. } => self.stop_work(session),
            EngineControl::StopCommand { session, message } => self.stop_command(session, message),
            EngineControl::SendNow(request) => self.send_now(request),
            EngineControl::CancelQueued { session, item } => self.cancel_item(session, item.as_str()),
            EngineControl::Rename { session, name } => self.rename(session, name),
            EngineControl::Delete { session } => self.delete(session),
            EngineControl::Revert { session, message } => self.revert(session, message),
            EngineControl::Unrevert { session } => {
                self.effect(&EngineRequest::delete(&["api", "session", session.as_str(), "revert"]))
            }
            EngineControl::Compact { session, tier, .. } => self.compact(session, *tier),
            // Neither the engine's routes nor the control pipe carries a transcript request: the
            // host has the cloud make transcripts (`application/cloud.rs`) and asks no engine for one.
            EngineControl::StartTranscript { .. } | EngineControl::CancelTranscript { .. } => {
                return Err(if self.phase() == ConnectionPhase::Open {
                    ControlFailure::Refused
                } else {
                    ControlFailure::EngineOffline
                });
            }
        };
        effect.controlled()
    }

    fn settle_elicitation(&self, reply: &ElicitationReply) -> Result<(), ControlFailure> {
        let owner = String::from(reply.owner.clone());
        let route = ["api", "session", &owner, "form", reply.id.as_str(), "reply"];
        let request = match &reply.resolution {
            ElicitationResolution::Submitted { answer } => EngineRequest::post(&route, &json!({ "answer": answer })),
            ElicitationResolution::Cancelled { message } => {
                let cancel = EngineRequest::delete(&route[..5]);
                message.iter().fold(cancel, |cancel, message| cancel.query("message", message))
            }
            // That it waited too long is for the engine to say.
            ElicitationResolution::TimedOut => return Err(ControlFailure::Refused),
        };
        // One that belongs to no session is found by its folder.
        let folder = match &reply.owner {
            ElicitationOwner::Global => lock(self.projector()).folder_of_elicitation(&reply.id),
            ElicitationOwner::Session(_) => None,
        };
        let request = folder.iter().fold(request, |request, folder| request.query("location[directory]", folder));
        match (self.effect(&request), &reply.resolution) {
            // Nobody waits for the answer any more, which is all that taking the question back is for.
            (Effect::Refused { status, tag }, ElicitationResolution::Cancelled { .. })
                if Effect::question_over(status, tag.as_deref()) =>
            {
                Ok(())
            }
            (effect, _) => effect.controlled(),
        }
    }
}

impl EngineConnectionHandle {
    /// Answers one approval once. Only `once` and `reject` exist here: a lasting decision is the
    /// permissions domain's to keep, never the engine's.
    fn reply(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
        decision: &'static str,
    ) -> Result<(), MutationFailure<PermissionError>> {
        if fence.engine_generation != self.generation() || fence.account_epoch != self.account_epoch() {
            return Err(MutationFailure::definite(PermissionError::StaleFence));
        }
        let unknown = MutationFailure::definite(PermissionError::UnknownRequest);
        let session = lock(self.projector()).session_of_approval(request).ok_or(unknown)?;
        let route = ["api", "session", session.as_str(), "permission", request.as_str(), "reply"];
        let settled = || lock(self.projector()).approval_settled(request);
        match self.effect(&EngineRequest::post(&route, &json!({ "decision": decision }))) {
            Effect::Done(_) => {
                settled();
                Ok(())
            }
            Effect::Refused { status: 404, .. } => {
                settled();
                Err(MutationFailure::definite(PermissionError::UnknownRequest))
            }
            Effect::Refused { .. } | Effect::NotSent(_) => {
                Err(MutationFailure::definite(PermissionError::ReplyRefused))
            }
            Effect::Unconfirmed(cause) => {
                Err(MutationFailure::Ambiguous { correlation_id: request.as_str().to_owned(), cause })
            }
        }
    }
}

impl ApprovalReplyPort for EngineConnectionHandle {
    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionError>> {
        self.reply(request, fence, "once")
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionError>> {
        self.reply(request, fence, "reject")
    }
}

/// The models the connected engine registered, read from it on every snapshot and tagged with its
/// generation.
#[derive(Clone, Debug)]
pub struct LiveEngineRegistrationSource {
    connection: EngineConnectionHandle,
    directory: Option<CanonicalDirectory>,
    models_file: Option<LiveModelsFileAdapter>,
}

impl LiveEngineRegistrationSource {
    /// Reads the models registered for `directory`, or for the engine's own.
    pub const fn new(connection: EngineConnectionHandle, directory: Option<CanonicalDirectory>) -> Self {
        Self { connection, directory, models_file: None }
    }

    /// Falls back to the record an earlier engine left in the data root when a running engine does not
    /// answer, as long as that one registered its models for what `now` says.
    pub fn with_models_file(self, layout: &ResolvedDataLayout, now: RegistersFor) -> Self {
        let record = LiveModelsFileAdapter::new(layout, self.connection.generation()).fitting(now);
        Self { models_file: Some(record), ..self }
    }

    fn read_registered(&self) -> Result<Vec<EngineModelRef>, EngineReadError> {
        #[derive(Deserialize)]
        struct Listing {
            data: Vec<Row>,
        }
        #[derive(Deserialize)]
        struct Row {
            id: String,
            #[serde(rename = "providerID")]
            provider_id: String,
        }
        let folder = self.directory.as_ref().map(|directory| self.connection.directories().to_engine(directory));
        let folder = folder.transpose().map_err(|_| EngineReadError::Refused)?;
        let models = EngineRequest::get(&["api", "model"]);
        let rows = find_in_folder(&self.connection, models, folder.as_deref(), |answer| {
            let listing = Listing::deserialize(answer).map_err(|_| EngineReadError::Malformed)?;
            Ok(Some(listing.data).filter(|rows| !rows.is_empty()))
        })?;
        let row = |row: Row| {
            Some(EngineModelRef {
                provider_id: ProviderId::new(row.provider_id).ok()?,
                model_id: ModelId::new(row.id).ok()?,
            })
        };
        let mut models: Vec<_> =
            rows.unwrap_or_default().into_iter().map(row).collect::<Option<_>>().ok_or(EngineReadError::Malformed)?;
        models.sort_unstable_by(|left, right| {
            (&left.provider_id, &left.model_id).cmp(&(&right.provider_id, &right.model_id))
        });
        models.dedup();
        Ok(models)
    }
}

impl RegistrationSource for LiveEngineRegistrationSource {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        if self.connection.phase() != ConnectionPhase::Open {
            return Err(CatalogError::Stale);
        }
        let facts = match self.read_registered() {
            Ok(models) => EngineModelFacts::Ready(models),
            // Nothing listens yet: not ready is not the same as registering nothing.
            Err(EngineReadError::Unavailable(ExchangeFailure::NotSent(NotSentReason::Unreachable))) => {
                EngineModelFacts::NotReady
            }
            Err(EngineReadError::Unavailable(ExchangeFailure::NotSent(NotSentReason::Closed))) => {
                return Err(CatalogError::Stale);
            }
            Err(EngineReadError::Malformed) => return Err(CatalogError::Invalid),
            Err(_) => {
                return self.models_file.as_ref().map_or(Err(CatalogError::Unavailable), RegistrationSource::snapshot);
            }
        };
        Ok(EngineModelsSnapshot { generation: self.connection.generation(), facts })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
