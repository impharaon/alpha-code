//! Turns the engine's events into what the domains apply. It keeps only what a later event does not
//! repeat: queued prompts until they are delivered, running tool calls, and the open turn.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, CanonicalDirectory, ElicitationRequestId, EngineGeneration, InboxItemId,
    MessageId, PartId, SessionId,
};
use codepuppy_contracts::primitives::{EpochFence, UtcTimestamp};
use codepuppy_contracts::session::{ElicitationOwner, ElicitationPrompt};
use codepuppy_session::InboxEvent;
use codepuppy_session::timeline::{
    CompactionSummaryPart, EventSeq, HistoryMessage, LiveEvent, MessageFacts, MessageRole, PartPayload, Span,
    StoppedPart, TimelineEvent,
};
use codepuppy_session::tool_display::ToolCallStatus;
use serde::Deserialize;
use serde_json::{Value, json};

use super::phase::Phases;
use super::{ApprovalSource, EngineApproval, EngineElicitation, EngineLiveNotification};
use crate::connection::history::{helper_of, is_of_a_run};
use crate::connection::{DirectoryRefusal, DirectoryTranslator};
use crate::session_shapes::{
    ToolDisplay, ToolDisplays, ToolReport, TurnTracker, VIDEO_PROGRESS_KEY, WORK_MODEL_KEY, answer_facts, checkpoint,
    delivered_message, delivery_of, error_part_id, error_payload, failed, message_id_of_event, moment, project_message,
    queued_prompt, reasoning_payload, text, text_payload, tool_part_id, tool_payload,
};

/// Most approvals whose session is remembered while they wait, and as many questions with their folder.
const MAX_OPEN_REQUESTS: usize = 4096;

/// A tool call between its start and its end.
#[derive(Debug)]
struct OpenTool {
    name: String,
    input: Value,
    metadata: Value,
    began: Option<UtcTimestamp>,
}

/// Merges metadata entries from `next` into `into`. Returns true when something was added or changed that a card tells
/// while its call goes on: a subagent fact (`sessionID` or `codepuppyWorkModel`), how far an install came (`stage`), or
/// how far it is with a video.
fn merge_metadata(into: &mut Value, next: Option<&Value>) -> bool {
    let Some(incoming) = next.and_then(Value::as_object) else { return false };
    if !into.is_object() {
        *into = Value::Object(serde_json::Map::new());
    }
    let Some(target) = into.as_object_mut() else { return false };
    let mut has_new_fact = false;
    for (key, value) in incoming {
        let is_told = matches!(key.as_str(), "sessionID" | WORK_MODEL_KEY | VIDEO_PROGRESS_KEY | "stage");
        if is_told && target.get(key) != Some(value) {
            has_new_fact = true;
        }
        target.insert(key.clone(), value.clone());
    }
    has_new_fact
}

#[derive(Debug, Default)]
struct SessionState {
    turns: TurnTracker,
    /// The engine is at a turn.
    is_running: bool,
    /// Queued items whose delivery will not repeat their content.
    inbox: BTreeMap<String, Value>,
    tools: BTreeMap<String, OpenTool>,
    /// The running compaction's message.
    compaction: Option<String>,
    /// Running shell commands: the message each one is shown as, and when it began.
    shells: BTreeMap<String, (String, Value)>,
    /// Assistant messages showing an error, which a retried step takes back.
    failed: BTreeSet<String>,
    /// The one of them that says that it was stopped.
    stopped: Option<String>,
    /// Its own: every session numbers its calls as its model does.
    displays: ToolDisplays,
    /// The assistant message that is written.
    written: Option<MessageId>,
    phases: Phases,
}

/// The one projection of a connection's events.
#[derive(Debug)]
pub(crate) struct EventProjector {
    fence: EpochFence,
    directories: DirectoryTranslator,
    /// Arrival order within this connection.
    seq: u64,
    sessions: BTreeMap<String, SessionState>,
    /// Every session this engine was seen to have, deleted ones included.
    seen: BTreeSet<SessionId>,
    /// The session each waiting approval belongs to; a reply must name both.
    approvals: BTreeMap<ApprovalRequestId, SessionId>,
    /// The folder each waiting question that belongs to no session was asked in, as the engine names it; an
    /// answer must name both.
    elicitations: BTreeMap<ElicitationRequestId, String>,
}

fn message_events(messages: Vec<HistoryMessage>) -> impl Iterator<Item = TimelineEvent> {
    messages.into_iter().flat_map(|message| {
        let HistoryMessage { id, role, turn_id, facts, parts } = message;
        let started = TimelineEvent::MessageStarted { message_id: id.clone(), role, turn_id };
        let known =
            (facts != MessageFacts::default()).then(|| TimelineEvent::MessageFacts { message_id: id.clone(), facts });
        let parts = parts.into_iter().map(move |part| TimelineEvent::PartUpserted {
            message_id: id.clone(),
            part_id: part.id,
            part: part.payload,
        });
        [started].into_iter().chain(known).chain(parts)
    })
}

fn upsert(message: &str, part: String, payload: PartPayload) -> Option<TimelineEvent> {
    Some(TimelineEvent::PartUpserted {
        message_id: MessageId::new(message).ok()?,
        part_id: PartId::new(part).ok()?,
        part: payload,
    })
}

impl EventProjector {
    pub fn new(generation: EngineGeneration, account_epoch: AccountEpoch, directories: DirectoryTranslator) -> Self {
        Self {
            fence: EpochFence { account_epoch, engine_generation: generation, workspace_id: None },
            directories,
            seq: 0,
            sessions: BTreeMap::new(),
            seen: BTreeSet::new(),
            approvals: BTreeMap::new(),
            elicitations: BTreeMap::new(),
        }
    }

    /// The position of the last event projected. A history read after this holds all of them.
    pub fn seq(&self) -> EventSeq {
        EventSeq::new(self.seq)
    }

    /// Whose tool each running call of `session` is.
    pub fn displays(&self, session: &SessionId) -> ToolDisplays {
        self.sessions.get(session.as_str()).map(|state| state.displays.clone()).unwrap_or_default()
    }

    /// Whether the engine had this session once, so its absence means it was deleted.
    pub fn has_seen(&self, session: &SessionId) -> bool {
        self.seen.contains(session)
    }

    pub fn saw_session(&mut self, session: &SessionId) {
        if !self.seen.contains(session) {
            self.seen.insert(session.clone());
        }
    }

    /// Takes over what a history read found, so events that only name an item can be projected.
    pub fn adopt_history(&mut self, session: &SessionId, inbox: &[Value], turns: Option<TurnTracker>) {
        self.saw_session(session);
        let state = self.sessions.entry(session.as_str().to_owned()).or_default();
        for item in inbox {
            if let Some(id) = text(item, "id") {
                state.inbox.entry(id.to_owned()).or_insert_with(|| item.clone());
            }
        }
        state.is_running = turns.is_some();
        if state.turns.current().is_none()
            && let Some(turns) = turns
        {
            state.turns = turns;
        }
    }

    pub fn session_of_approval(&self, request: &ApprovalRequestId) -> Option<SessionId> {
        self.approvals.get(request).cloned()
    }

    pub fn approval_settled(&mut self, request: &ApprovalRequestId) {
        self.approvals.remove(request);
    }

    /// The approval a `Permission.Request` describes, remembered until it is answered.
    pub fn adopt_approval(&mut self, request: &Value, directory: Option<&str>) -> Option<EngineApproval> {
        let approval = EngineApproval {
            request: ApprovalRequestId::new(text(request, "id")?).ok()?,
            session: SessionId::new(text(request, "sessionID")?).ok()?,
            fence: self.fence.clone(),
            directory: self.directory(directory),
            action: text(request, "action")?.to_owned(),
            resources: request
                .get("resources")
                .and_then(Value::as_array)
                .map(|resources| resources.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default(),
            save: request
                .get("save")
                .and_then(Value::as_array)
                .map(|save| save.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default(),
            source: request.get("source").and_then(|source| {
                let message = MessageId::new(text(source, "messageID")?).ok()?;
                Some(ApprovalSource { message, call: text(source, "id")?.to_owned() })
            }),
            metadata: request.get("metadata").cloned().unwrap_or_default(),
            message: text(request, "message").map(str::to_owned),
        };
        while self.approvals.len() >= MAX_OPEN_REQUESTS {
            self.approvals.pop_first();
        }
        self.approvals.insert(approval.request.clone(), approval.session.clone());
        Some(approval)
    }

    /// The question a `Form.Info` describes. `None` for one this build cannot read.
    pub fn adopt_elicitation(&mut self, form: &Value, directory: Option<&str>) -> Option<EngineElicitation> {
        let prompt = ElicitationPrompt::deserialize(form).ok()?;
        if let (ElicitationOwner::Global, Some(directory)) = (&prompt.owner, directory) {
            while self.elicitations.len() >= MAX_OPEN_REQUESTS {
                self.elicitations.pop_first();
            }
            self.elicitations.insert(prompt.id.clone(), directory.to_owned());
        }
        // `packages/core/src/mcp/index.ts`.
        let is_of_connector = form.pointer("/metadata/kind").and_then(Value::as_str) == Some("mcp-elicitation");
        Some(EngineElicitation { prompt, is_of_connector, directory: self.directory(directory) })
    }

    /// The folder the question `id` was asked in, for one that belongs to no session.
    pub fn folder_of_elicitation(&self, id: &ElicitationRequestId) -> Option<String> {
        self.elicitations.get(id).cloned()
    }

    fn directory(&self, stated: Option<&str>) -> Result<CanonicalDirectory, DirectoryRefusal> {
        self.directories.to_host(stated.ok_or(DirectoryRefusal::Unstated)?)
    }

    /// What `event` means for the domains, in order. An event nobody needs projects to nothing.
    pub fn project(&mut self, event: &Value) -> Vec<EngineLiveNotification> {
        let Some(kind) = text(event, "type") else { return Vec::new() };
        let null = Value::Null;
        let data = event.get("data").unwrap_or(&null);
        let stated = event.get("location").and_then(|location| text(location, "directory"));
        match kind {
            "permission.asked" => {
                self.adopt_approval(data, stated).map(EngineLiveNotification::ApprovalAsked).into_iter().collect()
            }
            "permission.replied" => {
                let request = text(data, "requestID").and_then(|id| ApprovalRequestId::new(id).ok());
                let session = text(data, "sessionID").and_then(|id| SessionId::new(id).ok());
                let (Some(request), Some(session)) = (request, session) else { return Vec::new() };
                self.approval_settled(&request);
                let is_allowed = text(data, "reply").and_then(|reply| match reply {
                    "once" | "always" => Some(true),
                    "reject" => Some(false),
                    _ => None,
                });
                vec![EngineLiveNotification::ApprovalSettled { request, session, is_allowed }]
            }
            "form.created" => {
                let asked = data.get("form").and_then(|form| self.adopt_elicitation(form, stated));
                asked.map(EngineLiveNotification::ElicitationAsked).into_iter().collect()
            }
            "form.replied" | "form.cancelled" => {
                let id = text(data, "id").and_then(|id| ElicitationRequestId::new(id).ok());
                let owner = text(data, "sessionID").and_then(|id| ElicitationOwner::try_from(id.to_owned()).ok());
                let (Some(id), Some(owner)) = (id, owner) else { return Vec::new() };
                self.elicitations.remove(&id);
                vec![EngineLiveNotification::ElicitationSettled { id, owner }]
            }
            "filesystem.changed" => {
                let named = (text(event, "id"), text(data, "file"), self.directory(stated));
                let (Some(event), Some(file), Ok(directory)) = named else { return Vec::new() };
                // One that has no name here still says that something in its folder changed.
                let file = self.directories.to_host(file).map_or_else(|_| file.to_owned(), String::from);
                vec![EngineLiveNotification::FolderChanged { event: event.to_owned(), directory, file }]
            }
            "model.updated" | "provider.updated" | "integration.updated" | "models-dev.refreshed" => {
                vec![EngineLiveNotification::ModelsChanged]
            }
            "mcp.status.changed" => vec![EngineLiveNotification::ConnectorsChanged],
            "project.updated" => vec![EngineLiveNotification::ChatsChanged],
            _ => {
                let Some(session_kind) = kind.strip_prefix("session.") else { return Vec::new() };
                let Some(session) = text(data, "sessionID").and_then(|id| SessionId::new(id).ok()) else {
                    return Vec::new();
                };
                self.project_session(session_kind, &session, event, data, stated)
            }
        }
    }

    fn project_session(
        &mut self,
        kind: &str,
        session: &SessionId,
        event: &Value,
        data: &Value,
        stated: Option<&str>,
    ) -> Vec<EngineLiveNotification> {
        self.saw_session(session);
        let state = self.sessions.entry(session.as_str().to_owned()).or_default();
        let history_required = || EngineLiveNotification::HistoryRequired { session: session.clone() };
        let mut notifications = Vec::new();
        let events: Vec<TimelineEvent> = match kind {
            "inbox.delivered" => {
                let Some(id) = text(data, "inboxID") else { return Vec::new() };
                if let Some(item) = state.inbox.remove(id) {
                    state.deliver(id, &item, event)
                } else {
                    // Queued before this connection saw it: only the history has its content.
                    notifications.push(history_required());
                    inbox_event(id, |id| InboxEvent::Delivered { id }).into_iter().collect()
                }
            }
            "message.content.updated" => {
                return vec![history_required()];
            }
            "created" => {
                // What a subagent or an automation works in is no conversation of the user.
                let started = match helper_of(session, data) {
                    Some(helper) => Some(EngineLiveNotification::HelperStarted(helper)),
                    None => (!is_of_a_run(data.get("metadata"))).then_some(EngineLiveNotification::ChatsChanged),
                };
                return started.into_iter().collect();
            }
            "unarchived" | "moved" => return vec![EngineLiveNotification::ChatsChanged],
            "renamed" => {
                let name = text(data, "title").map(str::to_owned);
                let renamed = |name| EngineLiveNotification::ChatRenamed { session: session.clone(), name };
                return name.map(renamed).into_iter().collect();
            }
            "archived" => {
                return vec![EngineLiveNotification::ChatGone { session: session.clone(), is_deleted: false }];
            }
            "revert.committed" => {
                // What waited in the inbox since then is gone with it.
                notifications.push(history_required());
                let from = text(data, "to").and_then(|id| MessageId::new(id).ok());
                from.map(|message_id| TimelineEvent::HistoryCut { message_id }).into_iter().collect()
            }
            "deleted" => {
                self.sessions.remove(session.as_str());
                return vec![EngineLiveNotification::ChatGone { session: session.clone(), is_deleted: true }];
            }
            _ => state.apply(kind, event, data),
        };
        if events.is_empty() && notifications.is_empty() {
            return notifications;
        }
        let directory = self.directory(stated);
        let live = events.into_iter().map(|event| {
            self.seq += 1;
            EngineLiveNotification::SessionEvent {
                session: session.clone(),
                directory: directory.clone(),
                event: LiveEvent { generation: self.fence.engine_generation, seq: EventSeq::new(self.seq), event },
            }
        });
        // The events first: what they say is true whether or not the history is read again.
        let mut projected: Vec<_> = live.collect();
        projected.append(&mut notifications);
        projected
    }
}

fn inbox_event(id: &str, event: impl FnOnce(InboxItemId) -> InboxEvent) -> Option<TimelineEvent> {
    Some(TimelineEvent::Inbox(event(InboxItemId::new(id).ok()?)))
}

impl SessionState {
    /// A queued item became a message, or did its work without one.
    fn deliver(&mut self, id: &str, item: &Value, event: &Value) -> Vec<TimelineEvent> {
        let mut events = Vec::new();
        if let Some(mut message) = delivered_message(id, item) {
            message["time"] = json!({ "created": event.get("created") });
            events.extend(self.prompt_message(id, &message));
        }
        events.extend(inbox_event(id, |id| InboxEvent::Delivered { id }));
        events
    }

    /// A prompt in the timeline. The first one of a turn names the turn that runs.
    fn prompt_message(&mut self, id: &str, message: &Value) -> Vec<TimelineEvent> {
        let projected = project_message(message, None, &self.displays);
        if projected.is_empty() {
            return Vec::new();
        }
        let opened = self.turns.prompt(id);
        let turn = self.turns.current().cloned();
        let messages = projected.into_iter().map(|entry| HistoryMessage { turn_id: turn.clone(), ..entry }).collect();
        let mut events: Vec<_> = message_events(messages).collect();
        if opened {
            events.push(TimelineEvent::ExecutionStarted { turn_id: turn });
        }
        events
    }

    /// The card of a call once its provenance is known; the first one shown is final.
    fn tool(
        &self,
        data: &Value,
        call: &str,
        (status, ended): (ToolCallStatus, Option<UtcTimestamp>),
    ) -> Option<TimelineEvent> {
        let OpenTool { name, input, metadata, began } = self.tools.get(call)?;
        let (display, time) = (self.displays.get(call), Span { began: *began, ended });
        let report = ToolReport {
            name,
            display,
            input: Some(input),
            metadata: Some(metadata),
            content: data.get("content").and_then(Value::as_array).map(Vec::as_slice),
            status,
            time,
            error: data.get("error"),
        };
        upsert(text(data, "assistantMessageID")?, tool_part_id(call), tool_payload(report)?)
    }

    /// The end of an assistant message, and what it took.
    fn ended(&mut self, message_id: MessageId, at: Option<UtcTimestamp>, data: &Value) -> TimelineEvent {
        self.written.take_if(|written| *written == message_id);
        let time = Span { began: None, ended: at };
        let facts = MessageFacts { tokens: answer_facts(data, time).tokens, time, ..MessageFacts::default() };
        TimelineEvent::MessageFacts { message_id, facts }
    }

    /// The end of the message that is written, when nothing more is said of it.
    fn settled(&mut self, at: Option<UtcTimestamp>) -> Option<TimelineEvent> {
        let message_id = self.written.clone()?;
        Some(self.ended(message_id, at, &Value::Null))
    }

    fn apply(&mut self, kind: &str, event: &Value, data: &Value) -> Vec<TimelineEvent> {
        let mut events = self.apply_one(kind, event, data).unwrap_or_default();
        events.extend(moment(event, "created").and_then(|since| self.phases.after(kind, data, since)));
        events
    }

    /// `None` for an event that lacks what it needs.
    fn apply_one(&mut self, kind: &str, event: &Value, data: &Value) -> Option<Vec<TimelineEvent>> {
        let own_message = || text(event, "id").and_then(message_id_of_event);
        let at = moment(event, "created");
        let assistant = text(data, "assistantMessageID");
        let ordinal = || data.get("ordinal").and_then(Value::as_u64);
        let one = |event: Option<TimelineEvent>| Some(event.into_iter().collect::<Vec<_>>());
        match kind {
            // ── the inbox ──
            "inbox.enqueued" => {
                let (id, item) = (text(data, "inboxID")?, data.get("item")?);
                self.inbox.insert(id.to_owned(), item.clone());
                let item = queued_prompt(id, item)?;
                Some(vec![TimelineEvent::Inbox(InboxEvent::Enqueued { item })])
            }
            "inbox.delivery.changed" => {
                let delivery = delivery_of(data)?;
                one(inbox_event(text(data, "inboxID")?, |id| InboxEvent::DeliveryChanged { id, delivery }))
            }
            "inbox.cancelled" => {
                let id = text(data, "inboxID")?;
                self.inbox.remove(id);
                if !self.inbox.values().any(|item| text(item, "type") == Some("user")) {
                    self.phases.rests();
                }
                one(inbox_event(id, |id| InboxEvent::Cancelled { id }))
            }

            // ── the turn ──
            "execution.started" => {
                self.is_running = true;
                Some(vec![TimelineEvent::ExecutionStarted { turn_id: self.turns.current().cloned() }])
            }
            "execution.succeeded" => {
                self.is_running = false;
                self.turns.idle();
                Some(self.settled(at).into_iter().chain([TimelineEvent::ExecutionIdle]).collect())
            }
            "execution.failed" => {
                self.is_running = false;
                let turn = self.turns.current().cloned();
                let mut events: Vec<_> = self.settled(at).into_iter().collect();
                if !self.turns.idle()
                    && let Some(id) = own_message()
                {
                    let time = json!({ "created": event.get("created") });
                    let marker = json!({ "id": id, "type": "idle", "error": data.get("error"), "time": time });
                    events.extend(message_events(project_message(&marker, turn.as_ref(), &self.displays)));
                }
                events.push(TimelineEvent::ExecutionIdle);
                Some(events)
            }
            "execution.interrupted" => {
                self.is_running = false;
                // The turn is not over for an engine that is shut down: whoever goes on with it goes on with the same.
                if text(data, "reason") == Some("shutdown") {
                    return Some(vec![TimelineEvent::ExecutionCutOff]);
                }
                let turn = self.turns.current().cloned();
                let mut events: Vec<_> = self.settled(at).into_iter().collect();
                let is_told = self.turns.idle();
                let id = if is_told { self.stopped.take() } else { own_message() };
                if let Some(id) = id {
                    if !is_told {
                        let time = json!({ "created": event.get("created") });
                        let marker = json!({ "id": id, "type": "idle", "outcome": "interrupted", "time": time });
                        events.extend(message_events(project_message(&marker, turn.as_ref(), &self.displays)));
                    }
                    // Only here it is said by whom.
                    let by_user = text(data, "reason") == Some("user");
                    events.extend(upsert(&id, error_part_id(&id), PartPayload::Stopped(StoppedPart { by_user })));
                }
                events.push(TimelineEvent::ExecutionInterrupted);
                Some(events)
            }

            "revert.staged" => {
                let message_id = Some(checkpoint(data)?);
                Some(vec![TimelineEvent::CheckpointMoved { message_id }])
            }
            "revert.cleared" => Some(vec![TimelineEvent::CheckpointMoved { message_id: None }]),

            // ── the assistant's steps ──
            "step.started" => {
                let id = assistant?;
                let message_id = MessageId::new(id).ok()?;
                let turn_id = self.turns.current().cloned();
                let mut events = Vec::new();
                if self.written.as_ref().is_some_and(|written| *written != message_id) {
                    events.extend(self.settled(at));
                }
                self.written = Some(message_id.clone());
                self.stopped = None;
                let time = Span { began: moment(data, "started").or(at), ended: None };
                let known =
                    TimelineEvent::MessageFacts { message_id: message_id.clone(), facts: answer_facts(data, time) };
                events.push(TimelineEvent::MessageStarted { message_id, role: MessageRole::Assistant, turn_id });
                events.push(known);
                if self.failed.remove(id) {
                    let (message_id, part_id) = (MessageId::new(id).ok()?, PartId::new(error_part_id(id)).ok()?);
                    events.push(TimelineEvent::PartRemoved { message_id, part_id });
                }
                Some(events)
            }
            "step.ended" => {
                let message_id = MessageId::new(assistant?).ok()?;
                Some(vec![self.ended(message_id, at, data)])
            }
            "step.failed" => {
                let id = assistant?;
                let mut events = vec![self.ended(MessageId::new(id).ok()?, at, data)];
                if let Some(error) = error_payload(data.get("error")) {
                    self.turns.error_reported();
                    self.failed.insert(id.to_owned());
                    self.stopped = matches!(error, PartPayload::Stopped(_)).then(|| id.to_owned());
                    events.extend(upsert(id, error_part_id(id), error));
                }
                Some(events)
            }
            "text.delta" | "reasoning.delta" => {
                let channel = kind.split('.').next()?;
                Some(vec![TimelineEvent::TextDelta {
                    message_id: MessageId::new(assistant?).ok()?,
                    part_id: PartId::new(format!("{}:{channel}:{}", assistant?, ordinal()?)).ok()?,
                    delta: text(data, "delta")?.to_owned(),
                }])
            }
            "text.ended" => one(upsert(
                assistant?,
                format!("{}:text:{}", assistant?, ordinal()?),
                text_payload(text(data, "text")?),
            )),
            // A delta alone would open a text part.
            "reasoning.started" => {
                let payload = reasoning_payload("", Span { began: at, ended: None });
                one(upsert(assistant?, format!("{}:reasoning:{}", assistant?, ordinal()?), payload))
            }
            "reasoning.ended" => {
                let payload = reasoning_payload(text(data, "text")?, Span { began: None, ended: at });
                one(upsert(assistant?, format!("{}:reasoning:{}", assistant?, ordinal()?), payload))
            }

            // ── tool calls ──
            "tool.input.started" => {
                let (call, name) = (text(data, "id")?, text(data, "name")?.to_owned());
                // A call of before under this number may have been left without an end.
                self.displays.forget(call);
                self.tools
                    .insert(call.to_owned(), OpenTool { name, input: Value::Null, metadata: Value::Null, began: at });
                None
            }
            "tool.called" => {
                let call = text(data, "id")?;
                let tool = self.tools.get_mut(call)?;
                tool.input = data.get("input").cloned().unwrap_or_default();
                tool.began = at.or(tool.began);
                // Shown now only if its provenance is known already; the extension states it next.
                self.displays.get(call)?;
                one(self.tool(data, call, (ToolCallStatus::Running, None)))
            }
            "tool.progress" => {
                let call = text(data, "id")?;
                let has_new_fact = self
                    .tools
                    .get_mut(call)
                    .is_some_and(|tool| merge_metadata(&mut tool.metadata, data.get("metadata")));
                if self.displays.get(call).is_none()
                    && let Some(display) = ToolDisplay::of_metadata(data.get("metadata"))
                {
                    self.displays.remember(call, display);
                    return one(self.tool(data, call, (ToolCallStatus::Running, None)));
                }
                if self.displays.get(call).is_some() && has_new_fact {
                    return one(self.tool(data, call, (ToolCallStatus::Running, None)));
                }
                None
            }
            "tool.success" | "tool.failed" => {
                let call = text(data, "id")?;
                if let Some(tool) = self.tools.get_mut(call) {
                    merge_metadata(&mut tool.metadata, data.get("metadata"));
                }
                if self.displays.get(call).is_none()
                    && let Some(display) = ToolDisplay::of_metadata(data.get("metadata"))
                {
                    self.displays.remember(call, display);
                }
                let status = if kind == "tool.success" {
                    ToolCallStatus::Completed
                } else {
                    // One that is still written has no input yet.
                    failed(self.tools.get(call).is_some_and(|tool| !tool.input.is_null()), data.get("error"))
                };
                let card = self.tool(data, call, (status, at));
                self.tools.remove(call);
                self.displays.forget(call);
                one(card)
            }

            // ── messages the engine writes itself ──
            "synthetic" => {
                let id = own_message()?;
                let mut message = data.as_object()?.clone();
                message.insert(String::from("id"), Value::from(id.as_str()));
                message.insert(String::from("type"), Value::from("synthetic"));
                message.insert(String::from("time"), json!({ "created": event.get("created") }));
                let mut events = self.prompt_message(&id, &Value::Object(message));
                if !self.is_running {
                    // It is only written down, as is the end of what a connector did in the background.
                    events.retain(|event| !matches!(event, TimelineEvent::ExecutionStarted { .. }));
                }
                Some(events)
            }
            "shell.started" | "shell.ended" => {
                let shell = data.get("shell")?;
                let run = text(shell, "id")?.to_owned();
                let now = event.get("created").cloned().unwrap_or_default();
                let (id, time) = if kind == "shell.started" {
                    let id = own_message()?;
                    self.shells.insert(run, (id.clone(), now.clone()));
                    (id, json!({ "created": now }))
                } else {
                    let (id, began) = self.shells.remove(&run)?;
                    (id, json!({ "created": began, "completed": now }))
                };
                let message = json!({
                    "id": id, "type": "shell", "command": shell.get("command"), "output": data.get("output"),
                    "time": time,
                });
                Some(message_events(project_message(&message, self.turns.current(), &self.displays)).collect())
            }
            "compaction.started" => {
                self.compaction = text(data, "inputID").map(str::to_owned).or_else(own_message);
                None
            }
            "compaction.ended" | "compaction.failed" => {
                let stated = text(data, "inputID").map(str::to_owned);
                let id = self.compaction.take().or(stated).or_else(own_message)?;
                let payload = if kind == "compaction.ended" {
                    let summary = text(data, "text").unwrap_or_default().to_owned();
                    PartPayload::CompactionSummary(CompactionSummaryPart { summary })
                } else {
                    error_payload(data.get("error"))?
                };
                let (message_id, turn_id) = (MessageId::new(id.as_str()).ok()?, self.turns.current().cloned());
                let started = TimelineEvent::MessageStarted { message_id, role: MessageRole::Assistant, turn_id };
                Some(std::iter::once(started).chain(upsert(&id, format!("{id}:compaction"), payload)).collect())
            }
            _ => None,
        }
    }
}
