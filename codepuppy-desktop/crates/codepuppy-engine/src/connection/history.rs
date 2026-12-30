//! Read-only views of a session: its whole history with what is queued and running, and the
//! approvals it waits for; of a folder: the questions that wait there; and of the engine: its projects with
//! the conversations in them.
//!
//! The read order makes the history safe to merge: the place in the event stream is taken first,
//! then the inbox is read before the messages. A prompt delivered in between is found in both and
//! kept once, as a message; one that arrives later is on the live stream.

use std::cmp::Reverse;
use std::collections::{BTreeSet, VecDeque};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
use codepuppy_session::timeline::{HistoryCheckpoint, HistoryExecution, HistoryMessage};
use codepuppy_session::{ChatListing, Helper, HistorySnapshot, LastAgent, LastModel, ListedChat, ListedProject};
use codepuppy_workspace::{ChatWrites, GitChangeKind, TurnPatch, TurnPatches};
use serde_json::Value;

use super::left_work::is_awaited;
use super::{EngineConnectionHandle, TurnLeft};
use crate::client::wire::lock;
use crate::client::{EngineRequest, ExchangeFailure};
use crate::ports::RUN_METADATA_KEY;
use crate::session_shapes::{checkpoint, end_calls, last_prompt, project_history, queued_prompt, text, writes_of};
use crate::sse::{EngineApproval, EngineElicitation};

/// Entries read per request; the engine allows no more messages.
const PAGE: &str = "200";
/// The messages of a turn are read in smaller ones: the one that opened it is mostly near.
pub(super) const TURN_PAGE: &str = "20";
/// Messages read per request where only the latest count: those of the user carry their pictures.
const FEW: &str = "10";
/// What the shipped application begins the name of a session with that nobody attends
/// (`packages/ui-mac/src/main/automation-scheduler.ts`); its list leaves them out by it.
const UNATTENDED_TITLE: &str = "⏱ 自动化";
/// Most pages read before the listing is taken for one that never ends.
pub(super) const MAX_PAGES: usize = 5_000;

/// How long an engine may take to open a folder.
const OPENS_WITHIN: Duration = Duration::from_secs(5);
const OPENS_POLL: Duration = Duration::from_millis(25);

/// A session of the engine and whom it works for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionLine {
    pub session: SessionId,
    /// Itself and behind it the ones it works for; none for one that works for nobody.
    pub line: Vec<Helper>,
    /// Whether it runs now.
    pub runs: bool,
}

/// A session and behind it the ones it works for. `None` where the engine does not name them all.
pub type Lineage = Result<Option<Vec<SessionId>>, EngineReadError>;

/// Why a read has no result. Reads have no effect and can be repeated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineReadError {
    #[error("the session does not exist")]
    SessionNotFound,
    #[error("the engine refused the read")]
    Refused,
    #[error("the engine gave no answer: {0}")]
    Unavailable(ExchangeFailure),
    #[error("the engine's answer was not understood")]
    Malformed,
    /// Nothing found says nothing yet: ask again later.
    #[error("the engine has not opened the folder yet")]
    Opening,
}

impl EngineReadError {
    /// Whether the same question may get its answer in a moment.
    pub const fn may_pass(self) -> bool {
        !matches!(self, Self::SessionNotFound | Self::Malformed)
    }

    /// Whether the engine said nothing at all yet: it is asked again later.
    pub const fn is_silence(self) -> bool {
        matches!(self, Self::Opening | Self::Unavailable(_))
    }
}

/// Reads a JSON answer.
pub(crate) fn read(connection: &EngineConnectionHandle, request: &EngineRequest) -> Result<Value, EngineReadError> {
    let answer = connection.send(request).map_err(EngineReadError::Unavailable)?;
    if answer.status == 404 && answer.error_tag().as_deref() == Some("SessionNotFoundError") {
        return Err(EngineReadError::SessionNotFound);
    }
    if !answer.is_success() {
        return Err(EngineReadError::Refused);
    }
    answer.json().ok_or(EngineReadError::Malformed)
}

/// Reads the `data` list of an answer.
pub(super) fn read_list(
    connection: &EngineConnectionHandle,
    request: &EngineRequest,
) -> Result<Vec<Value>, EngineReadError> {
    match read(connection, request)?.get_mut("data").map(Value::take) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(EngineReadError::Malformed),
    }
}

/// Asks about `folder`, as the engine names it; `None` for the engine's own.
pub(super) fn at(request: EngineRequest, folder: Option<&str>) -> EngineRequest {
    match folder {
        Some(folder) => request.query("location[directory]", folder),
        None => request,
    }
}

/// Waits until `folder` has its plugins, which it lists all at the same time.
pub(super) fn await_plugins(connection: &EngineConnectionHandle, folder: Option<&str>) -> Result<(), EngineReadError> {
    let plugins = at(EngineRequest::get(&["api", "plugin"]), folder);
    let until = Instant::now() + OPENS_WITHIN;
    loop {
        match read_list(connection, &plugins) {
            Ok(plugins) if !plugins.is_empty() => return Ok(()),
            Ok(_) if Instant::now() < until => thread::sleep(OPENS_POLL),
            Err(error @ EngineReadError::Unavailable(_)) => return Err(error),
            Ok(_) | Err(_) => return Err(EngineReadError::Opening),
        }
    }
}

/// What `find` finds in the answer to `request` about `folder`. What an
/// engine lists for a folder comes from its plugins, and one that is still opening the folder answers without
/// them. So nothing found is an answer only once the [folder has its plugins](await_plugins).
pub(crate) fn find_in_folder<T>(
    connection: &EngineConnectionHandle,
    request: EngineRequest,
    folder: Option<&str>,
    find: impl Fn(Value) -> Result<Option<T>, EngineReadError>,
) -> Result<Option<T>, EngineReadError> {
    let request = at(request, folder);
    if let Some(found) = find(read(connection, &request)?)? {
        return Ok(Some(found));
    }
    await_plugins(connection, folder)?;
    find(read(connection, &request)?)
}

/// One page of messages, newest first, and the cursor of the next older page.
pub(crate) fn read_messages(
    connection: &EngineConnectionHandle,
    session: &SessionId,
    limit: &str,
    cursor: Option<&str>,
) -> Result<(Vec<Value>, Option<String>), EngineReadError> {
    let request = EngineRequest::get(&["api", "session", session.as_str(), "message"]).query("limit", limit);
    message_page(connection, request, cursor)
}

/// The same with the messages of the type `kind` alone.
pub(super) fn read_messages_of(
    connection: &EngineConnectionHandle,
    session: &SessionId,
    kind: &str,
    limit: &str,
    cursor: Option<&str>,
) -> Result<(Vec<Value>, Option<String>), EngineReadError> {
    let request = EngineRequest::get(&["api", "session", session.as_str(), "message"]);
    message_page(connection, request.query("type", kind).query("limit", limit), cursor)
}

/// What `look` finds first in the messages of the type `kind` that `session` has, newest first.
pub(super) fn find_message<T>(
    connection: &EngineConnectionHandle,
    session: &SessionId,
    kind: &str,
    mut look: impl FnMut(&Value) -> Option<T>,
) -> Result<Option<T>, EngineReadError> {
    let mut cursor = None;
    for _ in 0..MAX_PAGES {
        let (page, next) = read_messages_of(connection, session, kind, FEW, cursor.as_deref())?;
        let found = page.iter().find_map(&mut look);
        if found.is_some() || next.is_none() {
            return Ok(found);
        }
        cursor = next;
    }
    Err(EngineReadError::Malformed)
}

/// The page of `request` for messages, newest first, that begins at `cursor`.
fn message_page(
    connection: &EngineConnectionHandle,
    request: EngineRequest,
    cursor: Option<&str>,
) -> Result<(Vec<Value>, Option<String>), EngineReadError> {
    // The cursor carries the order it was made with.
    let request = match cursor {
        Some(cursor) => request.query("cursor", cursor),
        None => request.query("order", "desc"),
    };
    let mut page = read(connection, &request)?;
    let next = page.get("cursor").and_then(|cursor| text(cursor, "next")).map(str::to_owned);
    match page.get_mut("data").map(Value::take) {
        Some(Value::Array(messages)) => Ok((messages, next)),
        _ => Err(EngineReadError::Malformed),
    }
}

/// The messages of the type `kind` that `session` has, newest first, back to `last`, or to its beginning where that is
/// not there.
pub(crate) fn read_back_to(
    connection: &EngineConnectionHandle,
    session: &SessionId,
    kind: &str,
    last: Option<&str>,
) -> Result<Vec<Value>, EngineReadError> {
    let mut messages = Vec::new();
    find_message(connection, session, kind, |message| {
        messages.push(message.clone());
        last.and_then(|last| (text(message, "id") == Some(last)).then_some(()))
    })?;
    Ok(messages)
}

/// The last few messages of the type `kind` that `session` has, newest first.
pub(crate) fn read_last_few(
    connection: &EngineConnectionHandle,
    session: &SessionId,
    kind: &str,
) -> Result<Vec<Value>, EngineReadError> {
    Ok(read_messages_of(connection, session, kind, FEW, None)?.0)
}

/// Whom the session `info` describes works for; `None` for one that works for nobody.
pub(crate) fn helper_of(session: &SessionId, info: &Value) -> Option<Helper> {
    let works_for = SessionId::new(text(info, "parentID")?).ok()?;
    Some(Helper { session: session.clone(), works_for, title: text(info, "title").map(str::to_owned) })
}

/// The line of `session`: itself and behind it the ones it works for, as far as they work for another one. A circle ends
/// where it comes back to one of them.
fn read_line(connection: &EngineConnectionHandle, session: &SessionId) -> Result<Vec<Helper>, EngineReadError> {
    let (mut line, mut asked) = (Vec::<Helper>::new(), session.clone());
    while line.iter().all(|known| known.session != asked) {
        let Some(helper) = helper_of(&asked, &read_info(connection, &asked)?) else { break };
        asked.clone_from(&helper.works_for);
        line.push(helper);
    }
    Ok(line)
}

/// The sessions that run now and those of `asked`, each with its [line](read_line). One that is gone meanwhile
/// is left out.
pub(super) fn lines(
    connection: &EngineConnectionHandle,
    asked: &BTreeSet<SessionId>,
) -> Result<Vec<SessionLine>, EngineReadError> {
    let active = active_sessions(connection)?;
    let mut lines = Vec::new();
    for session in active.union(asked) {
        match read_line(connection, session) {
            Ok(line) => lines.push(SessionLine { session: session.clone(), line, runs: active.contains(session) }),
            Err(EngineReadError::SessionNotFound) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(lines)
}

/// The chats that work for `session`, the one that changed last first.
pub(crate) fn read_helpers(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<Vec<Value>, EngineReadError> {
    read_chats(connection, &|chats| chats.query("parentID", session.as_str()))
}

/// Every chat that `of` asks for, the one that changed last first.
fn read_chats(
    connection: &EngineConnectionHandle,
    of: &dyn Fn(EngineRequest) -> EngineRequest,
) -> Result<Vec<Value>, EngineReadError> {
    let (mut chats, mut cursor) = (Vec::new(), None::<String>);
    for _ in 0..MAX_PAGES {
        let request = of(EngineRequest::get(&["api", "session"])).query("order", "desc").query("limit", PAGE);
        let request = match &cursor {
            Some(cursor) => request.query("cursor", cursor),
            None => request,
        };
        let mut page = read(connection, &request)?;
        cursor = page.get("cursor").and_then(|cursor| text(cursor, "next")).map(str::to_owned);
        let Some(Value::Array(read)) = page.get_mut("data").map(Value::take) else {
            return Err(EngineReadError::Malformed);
        };
        let is_last = cursor.is_none() || read.is_empty();
        chats.extend(read);
        if is_last {
            return Ok(chats);
        }
    }
    Err(EngineReadError::Malformed)
}

/// A subagent at work for a session.
pub(crate) struct AtWork {
    pub(crate) session: SessionId,
    /// Whether it works for that session itself, and not for one of its subagents.
    pub(crate) is_direct: bool,
    /// Whether it was sent out as a job, which waits also while its own turn rests. One that was woken by what it
    /// had sent out itself runs without any.
    pub(crate) has_job: bool,
}

/// The subagents at work for `session`, those that work for another one of them before that one.
pub(crate) fn read_helpers_at_work(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<Vec<AtWork>, EngineReadError> {
    connection.know_left_work()?;
    let jobs = read_list(connection, &running_jobs(session).query("kind", "subagent"))?;
    // Nobody works any more at what an earlier engine left.
    let jobs = jobs.iter().filter(|job| !connection.is_left(job));
    let jobs: BTreeSet<_> = jobs.filter_map(|job| SessionId::new(text(job, "id")?).ok()).collect();
    let mut at_work: Vec<_> = lines(connection, &jobs)?
        .into_iter()
        .filter_map(|line| Some((line.line.iter().position(|helper| &helper.works_for == session)?, line.session)))
        .collect();
    at_work.sort_by_key(|(depth, _)| Reverse(*depth));
    let view = |(depth, session)| AtWork { is_direct: depth == 0, has_job: jobs.contains(&session), session };
    Ok(at_work.into_iter().map(view).collect())
}

pub(crate) fn read_inbox(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<Vec<Value>, EngineReadError> {
    read_list(connection, &EngineRequest::get(&["api", "session", session.as_str(), "inbox"]))
}

/// The sessions the engine runs a turn of.
fn active_sessions(connection: &EngineConnectionHandle) -> Result<BTreeSet<SessionId>, EngineReadError> {
    let active = read(connection, &EngineRequest::get(&["api", "session", "active"]))?;
    let sessions = active.get("data").and_then(Value::as_object).ok_or(EngineReadError::Malformed)?;
    Ok(sessions.keys().filter_map(|session| SessionId::new(session.as_str()).ok()).collect())
}

/// Whether the engine runs a turn of the session.
pub(crate) fn read_active(connection: &EngineConnectionHandle, session: &SessionId) -> Result<bool, EngineReadError> {
    Ok(active_sessions(connection)?.contains(session))
}

/// The work a session and its subagents moved to the background.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Background {
    /// Some of it still runs. Its end wakes the session again, so the session is not done before that.
    pub runs: bool,
    /// Some that was waited for went with an earlier engine and wakes nobody.
    pub is_cut_off: bool,
}

/// What of its background work `session` still waits for (`experimental.job.list`).
pub(crate) fn read_background(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<Background, EngineReadError> {
    connection.know_left_work()?;
    let listed = read_list(connection, &running_jobs(session))?;
    let (left, runs): (Vec<_>, Vec<_>) = listed.iter().partition(|work| connection.is_left(work));
    Ok(Background { runs: !runs.is_empty(), is_cut_off: left.into_iter().any(is_awaited) })
}

/// What the engine says runs in the background for `session` and its subagents. Some of it may be left of an earlier
/// engine ([`EngineConnectionHandle::is_left`]).
fn running_jobs(session: &SessionId) -> EngineRequest {
    EngineRequest::get(&["api", "experimental", "job"])
        .query("sessionID", session.as_str())
        .query("status", "running")
        .query("descendants", "true")
}

pub(super) fn read_all_messages(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<Vec<Value>, EngineReadError> {
    let mut messages = Vec::new();
    let mut cursor = None;
    for _ in 0..MAX_PAGES {
        let (page, next) = read_messages(connection, session, PAGE, cursor.as_deref())?;
        messages.extend(page);
        cursor = next;
        if cursor.is_none() {
            messages.reverse();
            return Ok(messages);
        }
    }
    Err(EngineReadError::Malformed)
}

/// What the engine keeps about a session besides its messages.
pub(crate) fn read_info(connection: &EngineConnectionHandle, session: &SessionId) -> Result<Value, EngineReadError> {
    let mut answer = read(connection, &EngineRequest::get(&["api", "session", session.as_str()]))?;
    answer.get_mut("data").map(Value::take).ok_or(EngineReadError::Malformed)
}

/// The model the session `info` describes works with, as of its last prompt `message_id`. A session nobody
/// chose one for says none.
fn model_of(message_id: &MessageId, info: &Value) -> Option<LastModel> {
    let model = info.get("model")?;
    let reference = EngineModelRef {
        provider_id: ProviderId::new(text(model, "providerID")?).ok()?,
        model_id: ModelId::new(text(model, "id")?).ok()?,
    };
    let variant = text(model, "variant").and_then(|variant| ReasoningVariantId::new(variant).ok());
    Some(LastModel { message_id: message_id.clone(), model: reference, variant })
}

/// Every project with its conversations: no subagent's session, none the user archived, none an automation ran
/// in, none in which nothing was ever said, and none in a folder that has no name here. The engine answers it
/// from what it stored and opens no folder for it.
pub(super) fn list(connection: &EngineConnectionHandle) -> Result<ChatListing, EngineReadError> {
    let projects = read(connection, &EngineRequest::get(&["api", "project"]))?;
    let projects = projects.as_array().ok_or(EngineReadError::Malformed)?;
    let projects = projects.iter().filter_map(|project| listed_project(connection, project)).collect();
    let default_folder = connection.default_directory().cloned();
    let chats = read_chats(connection, &|chats| chats.query("parentID", "null").query("archived", "false"))?;
    let chats = chats.iter().filter_map(|info| listed_chat(connection, info)).collect();
    Ok(ChatListing { projects, chats, default_folder })
}

/// The folder the engine calls the project of everything that is in no repository.
const NO_REPOSITORY: &str = "/";

fn listed_project(connection: &EngineConnectionHandle, info: &Value) -> Option<ListedProject> {
    let id = text(info, "id")?.to_owned();
    let folder = match text(info, "canonical")? {
        NO_REPOSITORY => None,
        folder => Some(connection.directories().to_host(folder).ok()?),
    };
    let name = text(info, "name").filter(|name| !name.trim().is_empty()).map(str::to_owned);
    Some(ListedProject { id, folder, name })
}

/// Whether `metadata` is that of a session an automation runs in.
pub(crate) fn is_of_a_run(metadata: Option<&Value>) -> bool {
    metadata.is_some_and(|metadata| metadata.get(RUN_METADATA_KEY).is_some())
}

fn listed_chat(connection: &EngineConnectionHandle, info: &Value) -> Option<ListedChat> {
    let time = info.get("time")?;
    let title = text(info, "title").filter(|title| !title.trim().is_empty());
    let ever_ran = time.get("busy").or_else(|| time.get("idle")).is_some();
    if is_of_a_run(info.get("metadata"))
        || title.is_some_and(|title| title.starts_with(UNATTENDED_TITLE))
        || (title.is_none() && !ever_ran)
    {
        return None;
    }
    let updated_ms = time.get("updated").and_then(Value::as_u64)?;
    Some(ListedChat {
        session: SessionId::new(text(info, "id")?).ok()?,
        title: title.map(str::to_owned),
        updated_ms,
        directory: connection.directories().to_host(text(info.get("location")?, "directory")?).ok()?,
        project: text(info, "projectID").map(str::to_owned),
    })
}

/// When the turn began that `info` of a session knows no end of.
pub(super) fn open_turn(info: &Value) -> Option<u64> {
    let at = |moment: &str| info.get("time")?.get(moment)?.as_u64();
    at("busy").filter(|began| at("idle").is_none_or(|ended| *began > ended))
}

/// Whether the last turn of `session` ended with an engine that is gone: `info` knows no end of it, and this engine
/// does not run it. An engine notes the end of a turn before it calls the session inactive, so one that ended or
/// began while this was read is told apart by a second look.
pub(crate) fn was_cut_off(
    connection: &EngineConnectionHandle,
    session: &SessionId,
    info: &Value,
) -> Result<bool, EngineReadError> {
    let Some(began) = open_turn(info) else { return Ok(false) };
    Ok(!read_active(connection, session)? && open_turn(&read_info(connection, session)?) == Some(began))
}

pub(super) fn fetch(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<HistorySnapshot, EngineReadError> {
    let seq = lock(connection.projector()).seq();
    let running = read_active(connection, session)?;
    let inbox = read_inbox(connection, session)?;
    let mut stored = read_all_messages(connection, session)?;
    let last = last_prompt(&stored, &inbox);
    // What the messages do not say the session does. Unread, it is unknown, and the history stays good.
    let described = (last.is_some() || !running).then(|| read_info(connection, session));
    let info = described.as_ref().and_then(|info| info.as_ref().ok());
    let checkpoint = match (&last, info) {
        // Nobody said anything that could be taken back.
        (None, _) => Some(HistoryCheckpoint::End),
        (Some(_), Some(info)) => Some(checkpoint(info).map_or(HistoryCheckpoint::End, HistoryCheckpoint::Before)),
        (Some(_), None) => None,
    };
    let last_model = last.as_ref().zip(info).and_then(|((message_id, _), info)| model_of(message_id, info));
    let last_agent = last.and_then(|(message_id, agent)| {
        let agent = match agent {
            None => text(info?, "agent").map(str::to_owned),
            named => named,
        };
        Some(LastAgent { message_id, agent })
    });
    let is_cut_off = match &described {
        Some(described) if !running => described.as_ref().map_err(|unread| *unread).and_then(|info| {
            Ok(was_cut_off(connection, session, info)? || connection.waits_in_vain(session, &stored)?)
        }),
        _ => Ok(false),
    };
    if is_cut_off == Ok(true) {
        end_calls(&mut stored);
    }

    let mut projector = lock(connection.projector());
    let (messages, turns) = project_history(&stored, &projector.displays(session));
    let turn_id = turns.current().cloned();
    projector.adopt_history(session, &inbox, running.then_some(turns));
    drop(projector);
    let delivered = |id: &str| messages.iter().any(|message: &HistoryMessage| message.id.as_str() == id);
    let inbox = inbox
        .iter()
        .filter_map(|item| queued_prompt(text(item, "id")?, item))
        .filter(|item| !delivered(item.id.as_str()))
        .collect();
    let execution = if running {
        HistoryExecution::Running { turn_id }
    } else {
        match is_cut_off {
            Ok(true) => HistoryExecution::CutOff,
            Ok(false) => HistoryExecution::Idle,
            Err(_) => HistoryExecution::Unread,
        }
    };
    let generation = connection.generation();
    Ok(HistorySnapshot { generation, seq, messages, execution, inbox, checkpoint, last_agent, last_model })
}

/// The questions that wait for an answer in `directory`, those of its sessions and those of none.
pub(super) fn fetch_elicitations(
    connection: &EngineConnectionHandle,
    directory: &CanonicalDirectory,
) -> Result<Vec<EngineElicitation>, EngineReadError> {
    let directory = connection.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
    let request = EngineRequest::get(&["api", "form"]).query("location[directory]", &directory);
    let forms = read_list(connection, &request)?;
    let mut projector = lock(connection.projector());
    Ok(forms.iter().filter_map(|form| projector.adopt_elicitation(form, Some(&directory))).collect())
}

/// The message that opened the last turn of `session`: what the user wrote, or what the engine wrote itself once
/// the turn before had ended, as when a subagent comes back that went on in the background. What it writes
/// within a turn opens none. The rule is the released client's (`turnAnchor`,
/// `packages/ui-mac/src/renderer/services/engine-shapes.ts`); the engine left alone takes the last prompt.
fn turn_opened(connection: &EngineConnectionHandle, session: &SessionId) -> Result<Option<String>, EngineReadError> {
    let mut written: Option<String> = None;
    let mut cursor = None;
    for _ in 0..MAX_PAGES {
        let (page, next) = read_messages(connection, session, TURN_PAGE, cursor.as_deref())?;
        for message in &page {
            match text(message, "type") {
                Some("user") => return Ok(text(message, "id").map(str::to_owned)),
                Some("idle") if written.is_some() => return Ok(written),
                Some("shell") if written.is_none() => return Ok(None),
                Some("synthetic") if written.is_none() => {
                    let is_shown = text(message, "description").is_some_and(|said| !said.trim().is_empty());
                    written = text(message, "id").filter(|_| is_shown).map(str::to_owned);
                }
                _ => {}
            }
        }
        if next.is_none() {
            return Ok(None);
        }
        cursor = next;
    }
    Err(EngineReadError::Malformed)
}

/// The message that opened the last turn of `session` and the files it changed, each with the diff of the whole file. The engine compared
/// the folder before and after it. A file without a path is none, and one it does not say what became of
/// was modified.
pub(super) fn turn_changes(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<TurnPatches, EngineReadError> {
    let Some(opened) = turn_opened(connection, session)? else { return Ok(TurnPatches::default()) };
    let request = EngineRequest::get(&["api", "session", session.as_str(), "diff"]).query("from", &opened);
    let changed = read_list(connection, &request)?;
    let count = |file: &Value, name| {
        file.get(name).and_then(Value::as_u64).and_then(|count| u32::try_from(count).ok()).unwrap_or_default()
    };
    let patch = |file: &Value| {
        let path = text(file, "file").filter(|path| !path.is_empty())?;
        Some(TurnPatch {
            path: path.to_owned(),
            kind: match text(file, "status") {
                Some("added") => GitChangeKind::Added,
                Some("deleted") => GitChangeKind::Deleted,
                _ => GitChangeKind::Modified,
            },
            additions: count(file, "additions"),
            deletions: count(file, "deletions"),
            patch: text(file, "patch").unwrap_or_default().to_owned(),
        })
    };
    let files = changed.iter().filter_map(patch).collect();
    Ok(TurnPatches { opened: Some(MessageId::new(opened).map_err(|_| EngineReadError::Malformed)?), files })
}

/// What the tools of `session` wrote, and those of the subagents it sent out, and of theirs. One session
/// that cannot be read fails them all: half of them would say that the others wrote nothing.
pub(super) fn tool_writes(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<ChatWrites, EngineReadError> {
    let (mut writes, mut known) = (Vec::new(), BTreeSet::from([session.clone()]));
    let mut unread = VecDeque::from([session.clone()]);
    while let Some(session) = unread.pop_front() {
        for message in read_all_messages(connection, &session)? {
            let found = writes_of(&message);
            writes.extend(found.writes);
            unread.extend(found.children.into_iter().filter(|child| known.insert(child.clone())));
        }
    }
    Ok(ChatWrites { writes, sessions: known })
}

/// What the turn left that the prompt `opened` of `session` began. It goes as far as the next thing the user wrote
/// there, which belongs to a turn of its own, also in the subagents that went on for that one. What the engine writes
/// itself, as when a cloud task comes back, is still of this turn. `None` when the prompt is not there any more.
pub(super) fn turn_left(
    connection: &EngineConnectionHandle,
    session: &SessionId,
    opened: &MessageId,
) -> Result<Option<TurnLeft>, EngineReadError> {
    let messages = read_all_messages(connection, session)?;
    let mut turn = messages.iter().skip_while(|message| text(message, "id") != Some(opened.as_str()));
    if turn.next().is_none() {
        return Ok(None);
    }
    let (mut left, mut known) = (TurnLeft::default(), BTreeSet::from([session.clone()]));
    let (mut unread, mut until) = (VecDeque::new(), None);
    for message in turn {
        if text(message, "type") == Some("user") {
            until = message.get("time").and_then(|time| time.get("created")?.as_i64());
            break;
        }
        let said = said_in(message);
        if !said.is_empty() {
            left.said = said;
        }
        let found = writes_of(message);
        left.writes.extend(found.writes);
        unread.extend(found.children.into_iter().filter(|child| known.insert(child.clone())));
    }
    while let Some(child) = unread.pop_front() {
        let Ok(messages) = read_all_messages(connection, &child) else {
            left.unread += 1;
            continue;
        };
        for message in &messages {
            let found = writes_of(message);
            left.writes.extend(found.writes.into_iter().filter(|write| until.is_none_or(|until| write.at < until)));
            unread.extend(found.children.into_iter().filter(|child| known.insert(child.clone())));
        }
    }
    Ok(Some(left))
}

/// The words of an answer, without what the model thought before it.
fn said_in(message: &Value) -> String {
    if text(message, "type") != Some("assistant") {
        return String::new();
    }
    let parts = message.get("content").and_then(Value::as_array).into_iter().flatten();
    let texts = parts.filter(|part| text(part, "type") == Some("text")).filter_map(|part| text(part, "text"));
    texts.collect::<Vec<_>>().join("\n\n").trim().to_owned()
}

pub(super) fn fetch_approvals(
    connection: &EngineConnectionHandle,
    session: &SessionId,
) -> Result<Vec<EngineApproval>, EngineReadError> {
    let requests = read_list(connection, &EngineRequest::get(&["api", "session", session.as_str(), "permission"]))?;
    if requests.is_empty() {
        return Ok(Vec::new());
    }
    let info = read_info(connection, session)?;
    let directory = info.get("location").and_then(|location| text(location, "directory"));
    let mut projector = lock(connection.projector());
    Ok(requests.iter().filter_map(|request| projector.adopt_approval(request, directory)).collect())
}
