//! The engine's session messages in the timeline's shapes. The history reader and the live event
//! projection share it, so a message has the same id, parts and part ids whichever way it arrives.
//!
//! Part ids: `<message>:text:<n>` and `<message>:reasoning:<n>` count the parts of that kind, which
//! is the `ordinal` of the live events; `tool:<call>` names a tool call; `<message>:file:<n>`,
//! `<message>:error` and `<message>:compaction` the rest.
//!
//! A shape this module does not know is left out; it never fails a whole history.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{
    CanonicalToolId, ConnectorCallRef, ConnectorViewRef, InboxItemId, MessageId, PartId, RiskClassification, SessionId,
    ToolAuthority, ToolLocation, ToolOrigin, TurnId,
};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_platform::network::cloud::attachment::decoded_size;
use codepuppy_session::timeline::{
    AttachmentPart, CompactionSummaryPart, HistoryMessage, HistoryPart, MessageFacts, MessageRole, PartPayload,
    ReasoningPart, SaidAs, Span, StoppedPart, TextPart, TokenCount,
};
use codepuppy_session::tool_display::{CallFacts, ReportedToolCall, SubagentFacts, ToolCallStatus, WorkModel};
use codepuppy_session::tool_result;
use codepuppy_session::{QueuedPrompt, WaitsThere};
use serde::Deserialize;
use serde_json::Value;

use crate::attached;

mod failed_connectors;
pub(crate) mod failure;
mod installs;
mod pictures;
mod readings;
mod results;
mod video;
mod writes;
pub(crate) use video::VIDEO_PROGRESS_KEY;
pub(crate) use writes::writes_of;

/// The member of a tool call's metadata the shipped extension writes its provenance to.
pub(crate) const DISPLAY_KEY: &str = "codepuppyDisplay";
/// The member of a subagent call's metadata the extension writes its work model to (`packages/ext/src/work-model.ts`).
pub(crate) const WORK_MODEL_KEY: &str = "codepuppyWorkModel";
/// Most tool calls whose provenance is remembered while they run.
const MAX_REMEMBERED_TOOLS: usize = 4096;

pub(crate) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// A moment as the engine writes it, in milliseconds.
pub(crate) fn moment(value: &Value, key: &str) -> Option<UtcTimestamp> {
    value.get(key).and_then(Value::as_i64).map(UtcTimestamp::from_epoch_millis)
}

/// When a stored message or a part of it was.
fn span(stored: &Value) -> Span {
    let time = stored.get("time").unwrap_or(&Value::Null);
    Span { began: moment(time, "created"), ended: moment(time, "completed") }
}

fn token_count(tokens: &Value) -> TokenCount {
    let count = |at: &str| tokens.pointer(at).and_then(Value::as_u64).unwrap_or_default();
    TokenCount {
        input: count("/input"),
        output: count("/output"),
        reasoning: count("/reasoning"),
        cache_read: count("/cache/read"),
        cache_write: count("/cache/write"),
    }
}

fn model_ref(value: &Value) -> Option<EngineModelRef> {
    Some(EngineModelRef {
        provider_id: ProviderId::new(text(value, "providerID")?).ok()?,
        model_id: ModelId::new(text(value, "id")?).ok()?,
    })
}

/// What `value`, a stored answer or an event of one, says of who wrote it with how much.
pub(crate) fn answer_facts(value: &Value, time: Span) -> MessageFacts {
    let model = value.get("model").and_then(model_ref);
    let agent = text(value, "agent").map(str::to_owned);
    MessageFacts { time, agent, model, tokens: value.get("tokens").map(token_count), said_as: SaidAs::Words }
}

/// The message a session was taken back to, as `value` names it: what the engine says of a session, or that it
/// was taken back.
pub(crate) fn checkpoint(value: &Value) -> Option<MessageId> {
    MessageId::new(text(value.get("revert")?, "messageID")?).ok()
}

pub(crate) fn delivery_of(value: &Value) -> Option<PromptDelivery> {
    match text(value, "delivery")? {
        "queue" => Some(PromptDelivery::Queue),
        "steer" => Some(PromptDelivery::Steer),
        _ => None,
    }
}

pub(crate) const fn delivery_name(delivery: PromptDelivery) -> &'static str {
    match delivery {
        PromptDelivery::Queue => "queue",
        PromptDelivery::Steer => "steer",
    }
}

/// The message id the engine derives from an event: `evt_…` becomes `msg_…`.
pub(crate) fn message_id_of_event(event_id: &str) -> Option<String> {
    event_id.strip_prefix("evt_").map(|rest| format!("msg_{rest}"))
}

/// A user prompt waiting in the inbox. Other queued items are the engine's own work.
pub(crate) fn queued_prompt(id: &str, item: &Value) -> Option<QueuedPrompt> {
    if text(item, "type")? != "user" {
        return None;
    }
    Some(QueuedPrompt {
        id: InboxItemId::new(id).ok()?,
        text: item.get("payload").and_then(|payload| text(payload, "text")).unwrap_or_default().to_owned(),
        files: item.get("payload").map(stored_files).unwrap_or_default().iter().filter_map(attached_file).collect(),
        delivery: delivery_of(item)?,
    })
}

/// What of the user the inbox item `item` is, by whatever name it waits. `None` when it is nothing they asked for.
pub(crate) fn waits_there(item: &Value) -> Option<WaitsThere> {
    let id = text(item, "id")?;
    if text(item, "type")? == "compaction" {
        return Some(WaitsThere::Summary(InboxItemId::new(id).ok()?));
    }
    queued_prompt(id, item).map(WaitsThere::Said)
}

/// The message a delivered inbox item becomes: its payload under the item's id. `None` when it
/// becomes none (a compaction or a move).
pub(crate) fn delivered_message(id: &str, item: &Value) -> Option<Value> {
    let kind = text(item, "type").filter(|kind| matches!(*kind, "user" | "synthetic"))?;
    let mut message = item.get("payload")?.as_object()?.clone();
    message.insert(String::from("id"), Value::from(id));
    message.insert(String::from("type"), Value::from(kind));
    Some(Value::Object(message))
}

fn part(id: String, payload: PartPayload) -> Option<HistoryPart> {
    Some(HistoryPart { id: PartId::new(id).ok()?, payload })
}

pub(crate) fn text_payload(text: &str) -> PartPayload {
    PartPayload::Text(TextPart { text: text.to_owned() })
}

pub(crate) fn reasoning_payload(text: &str, time: Span) -> PartPayload {
    PartPayload::Reasoning(ReasoningPart { summary: text.to_owned(), time })
}

/// What the metadata of a message says that the user did not write but pressed that the last turn is to go on, as the
/// released client marks it (`CONTINUE_METADATA_KEY`).
pub(crate) const GOES_ON: &str = "codepuppyContinue";

/// The error of a turn or step, which may only say that it was stopped.
pub(crate) fn error_payload(error: Option<&Value>) -> Option<PartPayload> {
    let error = error?;
    let kind = text(error, "type").unwrap_or_default().to_ascii_lowercase();
    if kind.contains("abort") || kind.contains("interrupt") {
        return Some(PartPayload::Stopped(StoppedPart { by_user: false }));
    }
    Some(PartPayload::TurnError(failure::of_turn(error)))
}

pub(crate) fn error_part_id(message: &str) -> String {
    format!("{message}:error")
}

fn file_part_id(message: &str, index: usize) -> String {
    format!("{message}:file:{index}")
}

/// What the timeline calls the file at `index` among those that go out with `message`: they keep their order.
pub fn file_part(message: &MessageId, index: usize) -> Option<PartId> {
    PartId::new(file_part_id(message.as_str(), index)).ok()
}

/// The file of `message`, as the engine stores it, that the timeline has as `part`.
pub(crate) fn file_of<'a>(message: &'a Value, part: &PartId) -> Option<&'a Value> {
    let (id, files) = (text(message, "id")?, message.get("files")?.as_array()?);
    files.iter().enumerate().find(|(index, _)| file_part_id(id, *index) == part.as_str()).map(|(_, file)| file)
}

/// What stands at `index` in the answer of `call` in `message`, as the engine stores it.
pub(crate) fn given_of<'a>(message: &'a Value, call: &PartId, index: usize) -> Option<&'a Value> {
    let is_it = |item: &&Value| text(item, "id").is_some_and(|id| tool_part_id(id) == call.as_str());
    message.get("content")?.as_array()?.iter().find(is_it)?.pointer("/state/content")?.get(index)
}

fn stored_files(message: &Value) -> &[Value] {
    message.get("files").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// What `file` of a message is, as the engine stores it. `None` when that says neither what is in it nor where it is.
fn attached_file(file: &Value) -> Option<AttachmentPart> {
    let data = text(file, "data");
    if let Some(recorded) = text(file, "name").zip(data).and_then(|(name, data)| attached::recorded(name, data)) {
        return Some(recorded);
    }
    let mime = text(file, "mime").unwrap_or("application/octet-stream").to_owned();
    let url = match file.get("source").and_then(|source| text(source, "uri")) {
        Some(uri) => uri.to_owned(),
        None => format!("data:{mime};base64,{}", data?),
    };
    // Of a folder only what is in it went along.
    let size = data.filter(|_| mime != "application/x-directory").and_then(decoded_size);
    let filename = text(file, "name").map(str::to_owned);
    Some(AttachmentPart { mime, url, filename, size, reader: None })
}

fn file_parts(message_id: &str, message: &Value) -> Vec<HistoryPart> {
    let attachment = |(index, file): (usize, &Value)| {
        part(file_part_id(message_id, index), PartPayload::Attachment(attached_file(file)?))
    };
    stored_files(message).iter().enumerate().filter_map(attachment).collect()
}

/// The provenance snapshot the shipped extension writes for a tool call.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolDisplay {
    pub identity: ToolIdentity,
    technical_id: String,
    authority: ToolAuthority,
    #[serde(default)]
    location: Option<ToolLocation>,
    #[serde(default)]
    readable: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct ToolIdentity {
    pub source: ToolOrigin,
    pub origin: String,
    pub name: String,
}

/// One segment of a canonical tool id, with the characters permission patterns use escaped.
fn identity_segment(value: &str) -> String {
    value.chars().fold(String::with_capacity(value.len()), |mut out, ch| {
        match ch {
            '%' | ':' | '*' | '?' | '\\' | '/' => out.push_str(&format!("%{:02X}", u32::from(ch))),
            ch => out.push(ch),
        }
        out
    })
}

const fn origin_name(origin: ToolOrigin) -> &'static str {
    match origin {
        ToolOrigin::Builtin => "builtin",
        ToolOrigin::BuiltinV2 => "builtin-v2",
        ToolOrigin::Plugin => "plugin",
        ToolOrigin::Mcp => "mcp",
        ToolOrigin::Host => "host",
    }
}

fn canonical_tool_id(origin: ToolOrigin, namespace: &str, name: &str) -> Option<CanonicalToolId> {
    let id = format!("{}:{}:{}", origin_name(origin), identity_segment(namespace), identity_segment(name));
    CanonicalToolId::new(id).ok()
}

impl ToolDisplay {
    /// Whether the engine brings the tool itself.
    fn is_builtin(&self) -> bool {
        matches!(self.identity.source, ToolOrigin::Builtin | ToolOrigin::BuiltinV2) && self.identity.origin.is_empty()
    }

    pub fn of_metadata(metadata: Option<&Value>) -> Option<Self> {
        Self::deserialize(metadata?.get(DISPLAY_KEY)?).ok()
    }
}

/// The provenance of calls that are still running. The engine keeps it out of the stored history
/// until a call ends, and a card's first provenance is final.
#[derive(Clone, Debug, Default)]
pub(crate) struct ToolDisplays {
    known: BTreeMap<String, ToolDisplay>,
}

impl ToolDisplays {
    pub fn remember(&mut self, call: &str, display: ToolDisplay) {
        if self.known.len() < MAX_REMEMBERED_TOOLS || self.known.contains_key(call) {
            self.known.insert(call.to_owned(), display);
        }
    }

    pub fn forget(&mut self, call: &str) {
        self.known.remove(call);
    }

    pub fn get(&self, call: &str) -> Option<&ToolDisplay> {
        self.known.get(call)
    }
}

/// What a card says about the call's input: the first member that names its subject, or the first thing it asks the user.
pub(crate) fn input_summary(input: Option<&Value>) -> String {
    const SUBJECTS: [&str; 9] =
        ["command", "filePath", "path", "pattern", "query", "url", "description", "name", "prompt"];
    let input = input.unwrap_or(&Value::Null);
    let asked = || text(input.get("questions")?.get(0)?, "question");
    SUBJECTS.iter().find_map(|subject| text(input, subject)).or_else(asked).unwrap_or_default().to_owned()
}

/// What the model says a command is for.
fn purpose(input: Option<&Value>) -> Option<Box<str>> {
    let input = input?;
    text(input, "command")?;
    text(input, "description").map(Box::from)
}

/// Which model a subagent worked on and the one asked for that was not used.
fn work_model(metadata: Option<&Value>) -> Option<WorkModel> {
    let entry = metadata?.get(WORK_MODEL_KEY)?;
    let model = model_ref(entry.get("model")?)?;
    let instead_of = entry.get("insteadOf").and_then(model_ref);
    Some(WorkModel { model, instead_of })
}

/// The child session a subagent call started.
fn child_session(metadata: Option<&Value>) -> Option<SessionId> {
    SessionId::new(text(metadata?, "sessionID")?).ok()
}

/// Where the policy names the call of a connector and keeps what its view is given
/// (`packages/ext/src/policy/connector-call.ts`).
const CONNECTOR_CALL_KEY: &str = "codepuppyCall";

/// A call of a tool of a connector in a step, with what it was called with and what its view gets of the answer.
pub(crate) struct CalledConnector<'a> {
    pub call: ConnectorCallRef,
    pub input: Option<&'a Value>,
    pub result: Option<&'a Value>,
}

impl<'a> CalledConnector<'a> {
    /// The call `metadata` is of. The policy takes the mark from every tool that is of no connector.
    fn of(metadata: &'a Value, input: Option<&'a Value>) -> Option<Self> {
        let named = metadata.get(CONNECTOR_CALL_KEY)?;
        let view = named.get("view").and_then(|view| {
            let (server_key, resource_uri) = (text(view, "serverKey")?, text(view, "resourceUri")?);
            let is_view = resource_uri.starts_with("ui://");
            is_view
                .then(|| ConnectorViewRef { server_key: server_key.to_owned(), resource_uri: resource_uri.to_owned() })
        });
        let call = ConnectorCallRef {
            call_id: text(named, "id")?.to_owned(),
            connector: text(named, "connector")?.to_owned(),
            tool: text(named, "tool")?.to_owned(),
            view,
        };
        Some(Self { call, input, result: named.get("result") })
    }
}

/// The calls of connectors in the step of `display`: the step itself, or those the script of an `execute` made, which
/// the engine keeps as its rows.
pub(crate) fn connector_calls<'a>(
    display: Option<&ToolDisplay>,
    metadata: Option<&'a Value>,
    input: Option<&'a Value>,
) -> Vec<CalledConnector<'a>> {
    let (Some(display), Some(metadata)) = (display, metadata) else { return Vec::new() };
    if display.identity.source == ToolOrigin::Mcp {
        return CalledConnector::of(metadata, input).into_iter().collect();
    }
    let called = |row: &'a Value| CalledConnector::of(row.get("metadata")?, row.get("input"));
    script_calls(display, Some(metadata)).filter_map(called).collect()
}

/// What the script of an `execute` called, as the engine keeps it. Nothing for any other tool.
fn script_calls<'a>(display: &ToolDisplay, metadata: Option<&'a Value>) -> impl Iterator<Item = &'a Value> + use<'a> {
    let is_script = display.is_builtin() && display.identity.name == "execute";
    let rows = metadata.filter(|_| is_script).and_then(|metadata| metadata.get("toolCalls")?.as_array());
    rows.into_iter().flatten()
}

/// One tool call, as an event or the history has it.
pub(crate) struct ToolReport<'a> {
    pub name: &'a str,
    pub display: Option<&'a ToolDisplay>,
    pub input: Option<&'a Value>,
    pub metadata: Option<&'a Value>,
    /// What it told the model.
    pub content: Option<&'a [Value]>,
    pub status: ToolCallStatus,
    pub time: Span,
    pub error: Option<&'a Value>,
}

/// What became of a call that has `error`. One that `had_begun` as its engine ended was only given up by the next one
/// (`settleStaleToolCalls`, `packages/core/src/session/runner/llm.ts`): nobody looked what it did.
pub(crate) fn failed(had_begun: bool, error: Option<&Value>) -> ToolCallStatus {
    let is_given_up = error.is_some_and(|error| {
        let said = text(error, "message").unwrap_or_default();
        text(error, "type") == Some("aborted") && said.starts_with("Tool execution interrupted: ")
    });
    if had_begun && is_given_up { ToolCallStatus::Unknown } else { ToolCallStatus::Error }
}

/// What the engine reports of one tool call. Without a provenance snapshot nothing vouches for the
/// tool, so it is reported as third-party code and its card shows metadata only.
pub(crate) fn tool_payload(report: ToolReport<'_>) -> Option<PartPayload> {
    let picture = pictures::picture_of(&report).map(Box::new);
    let readings = readings::readings_of(&report);
    let ToolReport { name, display, input, metadata, content, status, time, error } = report;
    let error = error.filter(|_| status != ToolCallStatus::Unknown);
    let words = error.and_then(|error| text(error, "message"));
    let (origin, namespace, tool) = display.map_or((ToolOrigin::Plugin, "", name), |display| {
        (display.identity.source, display.identity.origin.as_str(), display.identity.name.as_str())
    });
    let is_engines = matches!(origin, ToolOrigin::Builtin | ToolOrigin::BuiltinV2);
    let is_subagent = is_engines && namespace.is_empty() && matches!(tool, "subagent" | "task");
    // Whether the cloud vouches for its tool the host looks at before anybody sees this.
    let is_clouds = namespace == "codepuppy-cloud" && origin == ToolOrigin::Plugin;
    let is_ours = is_engines || is_clouds;
    let cause = words.and_then(|words| failure::of_call(words, metadata, input, is_ours));
    let error = words.map(tool_result::error);
    // A picture has a card of its own, which says where it is.
    let made = display.filter(|_| status == ToolCallStatus::Completed && picture.is_none());
    let made = made.map(|display| writes::made_by(display, (input, metadata, content.unwrap_or_default())));
    let made = made.filter(|made| !made.is_empty()).map(Box::new);
    let file = input.filter(|_| is_engines).and_then(|input| writes::written_by(tool, input));
    let gave = content.filter(|_| is_ours && status == ToolCallStatus::Completed);
    let result = gave.and_then(|content| results::result_of(tool, input, metadata, content)).map(Box::new);
    let said = || content?.iter().find_map(|item| text(item, "text"));
    let install = display
        .filter(|_| origin == ToolOrigin::Plugin)
        .and_then(|_| installs::install_call(tool, input, metadata, words.or_else(said), status).map(Box::new));
    let subagent = is_subagent
        .then(|| {
            let facts = SubagentFacts { work_model: work_model(metadata), child_session: child_session(metadata) };
            (facts.work_model.is_some() || facts.child_session.is_some()).then(|| Box::new(facts))
        })
        .flatten();
    let calls: Vec<_> = connector_calls(display, metadata, input).into_iter().map(|called| called.call).collect();
    let connector_calls = Some(calls).filter(|calls| !calls.is_empty()).map(Box::new);
    let failed = failed_connectors::failed_in(display, metadata, status);
    let failed_connectors = Some(failed).filter(|failed| !failed.is_empty()).map(Box::new);
    let readings = Some(readings).filter(|readings| !readings.is_empty()).map(Box::new);
    let video = video::video_progress(metadata, status).map(Box::new);
    Some(PartPayload::ToolCall(Box::new(ReportedToolCall {
        canonical_id: canonical_tool_id(origin, namespace, tool)?,
        origin,
        claimed_authority: display.map_or(ToolAuthority::NotAsserted, |display| display.authority.clone()),
        location: display.and_then(|display| display.location.clone()).unwrap_or(ToolLocation::Local),
        // The engine rates no risk; the permissions domain classifies the request it asks about.
        risk: RiskClassification::Mid,
        status,
        title: display.map_or(name, |display| display.readable.as_deref().unwrap_or(&display.technical_id)).to_owned(),
        summary: input_summary(input),
        facts: CallFacts {
            time,
            purpose: purpose(input),
            error: error.map(Box::new),
            cause: cause.map(Box::new),
            result,
            made,
            file: file.map(|file| Box::new(file.to_owned())),
            install,
            subagent,
            connector_calls,
            failed_connectors,
            readings,
            picture,
            video,
        },
    })))
}

/// The document a tool of ours answered with.
fn answer_of(content: &[Value]) -> Option<Value> {
    serde_json::from_str(content.iter().find_map(|item| text(item, "text"))?).ok()
}

pub(crate) fn tool_part_id(call: &str) -> String {
    format!("tool:{call}")
}

/// A tool call as the engine stores it.
#[derive(Deserialize)]
struct StoredTool {
    id: String,
    name: String,
    state: StoredToolState,
    #[serde(default)]
    time: Value,
}

#[derive(Deserialize)]
struct StoredToolState {
    status: StoredToolStatus,
    #[serde(default)]
    input: Value,
    #[serde(default)]
    metadata: Value,
    /// What the call answered.
    #[serde(default)]
    content: Vec<Value>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredToolStatus {
    Streaming,
    Running,
    Completed,
    Error,
    /// No word of the engine's: [`end_calls`] says so.
    Unknown,
}

/// A stored tool call. One that still runs and whose provenance is not known yet is left out: the
/// live stream adds it once it is.
fn tool_part(tool: &Value, displays: &ToolDisplays) -> Option<HistoryPart> {
    let StoredTool { id, name, state, time } = StoredTool::deserialize(tool).ok()?;
    let status = match state.status {
        StoredToolStatus::Streaming => ToolCallStatus::Pending,
        StoredToolStatus::Running => ToolCallStatus::Running,
        StoredToolStatus::Completed => ToolCallStatus::Completed,
        StoredToolStatus::Error => failed(time.get("ran").is_some(), state.error.as_ref()),
        StoredToolStatus::Unknown => ToolCallStatus::Unknown,
    };
    let stored = ToolDisplay::of_metadata(Some(&state.metadata));
    let display = stored.as_ref().or_else(|| displays.get(&id));
    if display.is_none() && !status.is_terminal() {
        return None;
    }
    // A call waits before it runs: for its input, and for the user.
    let began = moment(&time, "ran").or_else(|| moment(&time, "created"));
    let time = Span { began, ended: moment(&time, "completed") };
    let (input, metadata, error) = (Some(&state.input), Some(&state.metadata), state.error.as_ref());
    let content = Some(state.content.as_slice());
    let report = ToolReport { name: &name, display, input, metadata, content, status, time, error };
    part(tool_part_id(&id), tool_payload(report)?)
}

/// Nobody works on the calls in `messages` any more. What became of one that had begun is unknown, and one that was
/// still being written never began. The engine itself gives them up only as the next turn begins ([`failed`]).
pub(crate) fn end_calls(messages: &mut [Value]) {
    let content = messages.iter_mut().filter_map(|message| message.get_mut("content")?.as_array_mut());
    for status in content.flatten().filter_map(|item| item.pointer_mut("/state/status")) {
        match status.as_str() {
            Some("running") => *status = Value::from("unknown"),
            Some("streaming") => *status = Value::from("error"),
            _ => {}
        }
    }
}

fn assistant_parts(id: &str, message: &Value, displays: &ToolDisplays) -> Vec<HistoryPart> {
    let content = message.get("content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    // A part still being written is stored empty; its text follows on the live stream.
    let open = message.get("time").is_none_or(|time| time.get("completed").is_none());
    let (mut texts, mut reasonings) = (0_u32, 0_u32);
    let mut parts: Vec<_> = content
        .iter()
        .filter_map(|item| match text(item, "type")? {
            "text" => {
                let ordinal = texts;
                texts += 1;
                let body = text(item, "text").filter(|body| open || !body.trim().is_empty())?;
                part(format!("{id}:text:{ordinal}"), text_payload(body))
            }
            "reasoning" => {
                let ordinal = reasonings;
                reasonings += 1;
                let body = text(item, "text").filter(|body| open || !body.trim().is_empty())?;
                part(format!("{id}:reasoning:{ordinal}"), reasoning_payload(body, span(item)))
            }
            "tool" => tool_part(item, displays),
            _ => None,
        })
        .collect();
    parts.extend(error_payload(message.get("error")).and_then(|error| part(error_part_id(id), error)));
    parts
}

/// The timeline messages one stored message becomes, in order.
pub(crate) fn project_message(message: &Value, turn: Option<&TurnId>, displays: &ToolDisplays) -> Vec<HistoryMessage> {
    let (Some(id), Some(kind)) = (text(message, "id"), text(message, "type")) else { return Vec::new() };
    let entry = |id: String, role: MessageRole, facts: MessageFacts, parts: Vec<HistoryPart>| {
        Some(HistoryMessage { id: MessageId::new(id).ok()?, role, turn_id: turn.cloned(), facts, parts })
    };
    let time = span(message);
    let sent = MessageFacts { time: Span { ended: None, ..time }, ..MessageFacts::default() };
    let first_text = |body: &str| part(format!("{id}:text:0"), text_payload(body));
    let projected = match kind {
        "user" => {
            let goes_on =
                message.get("metadata").and_then(|metadata| metadata.get(GOES_ON)) == Some(&Value::Bool(true));
            // One the user named among the words is part of what they say.
            let mut skills = message.get("skills").and_then(Value::as_array).into_iter().flatten();
            let is_named = |skill: &&Value| skill.get("mention").is_some_and(|mention| !mention.is_null());
            let called = skills.find(|skill| !is_named(skill)).and_then(|skill| text(skill, "id"));
            let mut parts: Vec<_> = match text(message, "text").filter(|body| !body.is_empty()) {
                _ if goes_on => part(format!("{id}:text:0"), PartPayload::GoesOn),
                // It is a message without a word as well.
                None if called.is_some() => first_text(""),
                body => body.and_then(first_text),
            }
            .into_iter()
            .collect();
            parts.extend(file_parts(id, message));
            let said_as = called.map_or(SaidAs::Words, |name| SaidAs::Skill(name.to_owned()));
            vec![entry(id.to_owned(), MessageRole::User, MessageFacts { said_as, ..sent }, parts)]
        }
        // Shown only when the engine gave it a description; the rest is context for the model.
        "synthetic" => {
            let Some(description) = text(message, "description").filter(|body| !body.trim().is_empty()) else {
                return Vec::new();
            };
            let facts = MessageFacts { said_as: SaidAs::Notice, ..sent };
            vec![entry(id.to_owned(), MessageRole::User, facts, first_text(description).into_iter().collect())]
        }
        "shell" => {
            let command = first_text(text(message, "command").unwrap_or_default());
            let mut entries = vec![entry(id.to_owned(), MessageRole::User, sent, command.into_iter().collect())];
            if let Some(output) = message.get("output").and_then(|output| text(output, "output")) {
                let reply = format!("{id}:assistant");
                let output = part(format!("{reply}:text:0"), text_payload(output));
                let facts = MessageFacts { time, ..MessageFacts::default() };
                entries.push(entry(reply, MessageRole::Assistant, facts, output.into_iter().collect()));
            }
            entries
        }
        "assistant" => {
            let parts = assistant_parts(id, message, displays);
            vec![entry(id.to_owned(), MessageRole::Assistant, answer_facts(message, time), parts)]
        }
        "compaction" => {
            let payload = match text(message, "status") {
                Some("completed") => {
                    let summary = text(message, "summary").unwrap_or_default().to_owned();
                    Some(PartPayload::CompactionSummary(CompactionSummaryPart { summary }))
                }
                Some("failed") => error_payload(message.get("error")),
                _ => None,
            };
            let Some(payload) = payload else { return Vec::new() };
            let parts = part(format!("{id}:compaction"), payload).into_iter().collect();
            vec![entry(id.to_owned(), MessageRole::Assistant, MessageFacts::default(), parts)]
        }
        "idle" => {
            let is_stopped = text(message, "outcome") == Some("interrupted");
            let stopped = is_stopped.then_some(PartPayload::Stopped(StoppedPart { by_user: false }));
            let Some(error) = error_payload(message.get("error")).or(stopped) else { return Vec::new() };
            let parts = part(error_part_id(id), error).into_iter().collect();
            // The turn was over when this was written.
            let facts = MessageFacts { time: Span { ended: time.began, ..time }, ..MessageFacts::default() };
            vec![entry(id.to_owned(), MessageRole::Assistant, facts, parts)]
        }
        _ => Vec::new(),
    };
    projected.into_iter().flatten().collect()
}

/// Follows the turns through a session: the first prompt after the session went idle opens one,
/// and prompts steered in while it runs belong to it.
#[derive(Clone, Debug, Default)]
pub(crate) struct TurnTracker {
    current: Option<TurnId>,
    /// True once an assistant message of the current turn reported an error.
    error_shown: bool,
}

impl TurnTracker {
    pub const fn current(&self) -> Option<&TurnId> {
        self.current.as_ref()
    }

    /// A prompt became a message. True when it opened a turn.
    pub fn prompt(&mut self, id: &str) -> bool {
        if self.current.is_some() {
            return false;
        }
        self.current = TurnId::new(id).ok();
        self.current.is_some()
    }

    pub const fn error_reported(&mut self) {
        self.error_shown = true;
    }

    /// The session went idle. True when an error of the turn is already on one of its messages.
    pub fn idle(&mut self) -> bool {
        self.current = None;
        std::mem::take(&mut self.error_shown)
    }
}

/// The last prompt of the user in a stored history, oldest message first, with the agent it went to. One
/// that still waits in `inbox` comes after every stored message. The agent is `None` when neither a switch
/// nor an answer names one: it is the one the session has.
pub(crate) fn last_prompt(messages: &[Value], inbox: &[Value]) -> Option<(MessageId, Option<String>)> {
    let is = |message: &Value, kind: &str| text(message, "type") == Some(kind);
    let queued = inbox.iter().rfind(|item| is(item, "user"));
    let at =
        if queued.is_some() { messages.len() } else { messages.iter().rposition(|message| is(message, "user"))? };
    let id = MessageId::new(text(queued.or_else(|| messages.get(at))?, "id")?).ok()?;
    let (before, after) = messages.split_at(at);
    // A switch names the agent from there on and the one before it, and an answer the one that gave it.
    let switched_to = || before.iter().rfind(|message| is(message, "agent-switched")).map(|it| text(it, "agent"));
    let next = || {
        after.iter().find_map(|message| match text(message, "type")? {
            "assistant" => Some(text(message, "agent")),
            "agent-switched" => Some(text(message, "previous")),
            _ => None,
        })
    };
    let answered = || before.iter().rfind(|message| is(message, "assistant")).map(|it| text(it, "agent"));
    let agent = switched_to().or_else(next).flatten().or_else(|| answered().flatten());
    Some((id, agent.map(str::to_owned)))
}

/// A whole stored history, oldest message first, and the turn it leaves open.
pub(crate) fn project_history(messages: &[Value], displays: &ToolDisplays) -> (Vec<HistoryMessage>, TurnTracker) {
    let mut turns = TurnTracker::default();
    let mut projected = Vec::with_capacity(messages.len());
    for message in messages {
        let turn = turns.current().cloned();
        match text(message, "type") {
            Some("idle") => {
                if !turns.idle() {
                    projected.extend(project_message(message, turn.as_ref(), displays));
                }
                continue;
            }
            Some("user" | "synthetic") => {
                let entries = project_message(message, None, displays);
                if !entries.is_empty() {
                    turns.prompt(text(message, "id").unwrap_or_default());
                }
                projected.extend(
                    entries.into_iter().map(|entry| HistoryMessage { turn_id: turns.current().cloned(), ..entry }),
                );
                continue;
            }
            Some("assistant") if error_payload(message.get("error")).is_some() => turns.error_reported(),
            _ => {}
        }
        projected.extend(project_message(message, turn.as_ref(), displays));
    }
    (projected, turns)
}
