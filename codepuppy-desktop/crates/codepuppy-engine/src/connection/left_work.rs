//! What an engine that is gone left behind: the calls it was working on, and the subagents and commands its chats went
//! on without. Ours takes none of it up again by itself (`docs/design/2026-11-08-1662-opencode2-rulings.md`, N1), and
//! what it started may outlive it. So every later engine lists the work as running for ever, and says of the calls only
//! that they were interrupted. What became of them is unknown until somebody looks.
//!
//! A chat that waited for such work was cut off. The model, which was told to wait for it and not to ask, hears of it
//! with the next message.

use std::collections::BTreeMap;
use std::sync::Mutex;

use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_session::tool_display::ToolCallStatus;
use serde_json::{Value, json};

use super::EngineConnectionHandle;
use super::history::{
    EngineReadError, MAX_PAGES, TURN_PAGE, open_turn, read_active, read_inbox, read_list, read_messages,
};
use crate::client::EngineRequest;
use crate::client::wire::lock;
use crate::session_shapes::{failed, text};

/// What tells the model about something that was left: the engine has a note once, however often it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Note {
    id: String,
    text: String,
}

impl Note {
    /// About the background work `entry` of the engine's list (`Job.Info`, `packages/schema/src/job.ts`), in the form
    /// it tells of an end in (`packages/core/src/session/background-result.ts`).
    fn on_work(entry: &Value) -> Option<Self> {
        let (kind, job) = (text(entry, "kind")?, text(entry, "id")?);
        // A subagent has the same name each time it is sent out.
        let began = began(entry)?;
        let (named, more) = match text(entry, "childSessionID") {
            Some(child) => {
                (format!("sessionID=\"{child}\""), " To go on with it, call subagent again with this sessionID.")
            }
            None => (format!("id=\"{job}\""), ""),
        };
        Some(Self {
            id: format!("msg_left_{began}_{job}"),
            text: format!(
                "<background-result kind=\"{kind}\" {named} state=\"unknown\">\n\
                 The engine ended while this ran. No result will follow, and nobody knows what became of it: it may \
                 have finished, failed, stopped halfway or still be running. Look at what is there before you do it \
                 again.{more}\n</background-result>"
            ),
        })
    }

    /// About the calls of the answer `message` that had begun and have no end, or were given up by the turn after it.
    fn on_calls(message: &Value) -> Option<Self> {
        let content = message.get("content")?.as_array()?;
        let has_no_end = |call: &&Value| {
            let has_begun = call.pointer("/time/ran").is_some_and(|at| !at.is_null());
            call.pointer("/state/status") == Some(&Value::from("running"))
                || failed(has_begun, call.pointer("/state/error")) == ToolCallStatus::Unknown
        };
        let tools: Vec<_> = content.iter().filter(has_no_end).filter_map(|call| text(call, "name")).collect();
        let id = text(message, "id").filter(|_| !tools.is_empty())?;
        Some(Self {
            id: format!("msg_left_{}", id.trim_start_matches("msg_")),
            text: format!(
                "<system-update>\n\
                 The engine ended while calls of a step of yours ran: {}. That they were interrupted is all it says, and \
                 nobody knows what became of them: each may have finished, failed, stopped halfway or still be running. \
                 One that waited for the user may not have begun. Look at what is there before you run one of them \
                 again.\n</system-update>",
                tools.join(", ")
            ),
        })
    }
}

/// Background work of an engine that is gone.
#[derive(Debug)]
struct LeftWork {
    session: String,
    note: Note,
    is_awaited: bool,
    /// The chat has the note among its messages.
    is_told: bool,
}

impl LeftWork {
    fn of(entry: &Value) -> Option<Self> {
        let session = text(entry, "sessionID")?.to_owned();
        Some(Self { session, note: Note::on_work(entry)?, is_awaited: is_awaited(entry), is_told: false })
    }
}

/// Whether a chat waits for the end of the background work `entry`: not where the user goes on using it.
pub(super) fn is_awaited(entry: &Value) -> bool {
    entry.get("persistent") != Some(&Value::Bool(true))
}

/// When the background work `entry` began.
fn began(entry: &Value) -> Option<u64> {
    entry.get("time")?.get("started")?.as_u64()
}

/// What the engine of a connection found left as it started, and what of it a chat has yet to hear.
#[derive(Debug, Default)]
pub(super) struct Left(Mutex<LeftState>);

#[derive(Debug, Default)]
struct LeftState {
    /// When this engine was asked for it first. What began before that was begun by one that is gone.
    since: Option<u64>,
    /// It did not say then what there is.
    is_unread: bool,
    work: Vec<LeftWork>,
    /// The turn of each chat that was cut off and whose calls the chat did not hear of yet, by when it began. As soon as
    /// the next one begins nothing else says that any more.
    turns: BTreeMap<String, u64>,
}

impl EngineConnectionHandle {
    /// Notes what was left. To be asked `now`, before this engine is given anything to do: whatever it lists then was
    /// begun by one that is gone. Unread, it is asked for again as soon as somebody wants to know.
    pub(crate) fn look_for_left_work(&self, now: UtcTimestamp) {
        let listed = self.running_work();
        let mut left = lock(&self.inner.left.0);
        (left.since, left.is_unread) = (u64::try_from(now.epoch_millis()).ok(), listed.is_err());
        left.work = listed.unwrap_or_default().iter().filter_map(LeftWork::of).collect();
    }

    fn running_work(&self) -> Result<Vec<Value>, EngineReadError> {
        read_list(self, &EngineRequest::get(&["api", "experimental", "job"]).query("status", "running"))
    }

    /// Has the engine say what was left, when it did not yet. By now it lists what it began itself as well.
    pub(super) fn know_left_work(&self) -> Result<(), EngineReadError> {
        if !lock(&self.inner.left.0).is_unread {
            return Ok(());
        }
        let listed = self.running_work()?;
        let mut left = lock(&self.inner.left.0);
        if std::mem::take(&mut left.is_unread) {
            let since = left.since;
            let is_before = |entry: &&Value| began(entry).zip(since).is_some_and(|(began, since)| began < since);
            left.work = listed.iter().filter(is_before).filter_map(LeftWork::of).collect();
        }
        Ok(())
    }

    /// Whether nobody goes on with the background work `entry` any more, whatever the engine says. What was left has to be
    /// [known](Self::know_left_work).
    pub(super) fn is_left(&self, entry: &Value) -> bool {
        Note::on_work(entry).is_some_and(|note| lock(&self.inner.left.0).work.iter().any(|work| work.note == note))
    }

    /// Whether `session` waits for something that will not come, and none of its `messages` says so.
    pub(super) fn waits_in_vain(&self, session: &SessionId, messages: &[Value]) -> Result<bool, EngineReadError> {
        self.know_left_work()?;
        let is_told = |note: &Note| messages.iter().any(|message| text(message, "id") == Some(&note.id));
        let left = lock(&self.inner.left.0);
        Ok(left.work.iter().any(|work| work.is_awaited && work.session == session.as_str() && !is_told(&work.note)))
    }

    /// `session`, which `info` describes, is about to work, and then nothing says any more that a turn there was cut off:
    /// it is kept until the chat heard of it.
    pub(crate) fn keep_left_turn(&self, session: &SessionId, info: &Value) {
        let Some(began) = open_turn(info) else { return };
        let is_of_before = lock(&self.inner.left.0).since.is_some_and(|since| began < since);
        if is_of_before || read_active(self, session) == Ok(false) {
            lock(&self.inner.left.0).turns.entry(session.as_str().to_owned()).or_insert(began);
        }
    }

    /// What `session`, which `info` describes, was not told yet of the calls and the work an engine left there. Nothing
    /// while something runs there: that was told as it began.
    fn untold(&self, session: &SessionId, info: &Value) -> Result<Vec<Note>, EngineReadError> {
        self.keep_left_turn(session, info);
        self.know_left_work()?;
        let (mut notes, cut_off) = {
            let left = lock(&self.inner.left.0);
            let due = left.work.iter().filter(|work| work.session == session.as_str() && !work.is_told);
            (due.map(|work| work.note.clone()).collect::<Vec<_>>(), left.turns.get(session.as_str()).copied())
        };
        if (notes.is_empty() && cut_off.is_none()) || read_active(self, session)? {
            return Ok(Vec::new());
        }
        if let Some(began) = cut_off {
            let calls = self.calls_left(session, began)?;
            if calls.is_empty() {
                lock(&self.inner.left.0).turns.remove(session.as_str());
            }
            notes.extend(calls);
        }
        Ok(notes)
    }

    /// About the calls that have no end since the turn of `session` that began at `began`, whose answers may be many.
    fn calls_left(&self, session: &SessionId, began: u64) -> Result<Vec<Note>, EngineReadError> {
        let is_before = |message: &Value| {
            let created = message.pointer("/time/created").and_then(Value::as_u64);
            text(message, "type") == Some("assistant") && created.is_some_and(|created| created < began)
        };
        let (mut notes, mut cursor) = (Vec::new(), None);
        for _ in 0..MAX_PAGES {
            let (page, next) = read_messages(self, session, TURN_PAGE, cursor.as_deref())?;
            notes.extend(page.iter().take_while(|message| !is_before(message)).filter_map(Note::on_calls));
            if next.is_none() || page.iter().any(is_before) {
                return Ok(notes);
            }
            cursor = next;
        }
        Err(EngineReadError::Malformed)
    }

    /// Tells `session`, which `info` describes, what became of the calls and the work an engine left there: the notes
    /// wait for the next message, which has to steer to go to the model in one go with them. What waits there now, them
    /// included; `None` when there is nothing to tell. What it was not told, it is owed.
    pub(crate) fn tell_of_left_work(
        &self,
        session: &SessionId,
        info: &Value,
    ) -> Result<Option<Vec<Value>>, EngineReadError> {
        let notes = self.untold(session, info)?;
        if notes.is_empty() {
            return Ok(None);
        }
        for Note { id, text } in &notes {
            let note = json!({ "id": id, "text": text, "resume": false });
            self.done(&EngineRequest::post(&["api", "session", session.as_str(), "synthetic"], &note))?;
        }
        let waiting = read_inbox(self, session)?;
        let mut left = lock(&self.inner.left.0);
        left.turns.remove(session.as_str());
        if !waiting.iter().any(|item| notes.iter().any(|note| text(item, "id") == Some(&note.id))) {
            left.work.iter_mut().filter(|work| notes.contains(&work.note)).for_each(|work| work.is_told = true);
            return Ok(None);
        }
        Ok(Some(waiting))
    }
}

/// The message of the user that goes out next of what is `waiting`.
pub(crate) fn next_of_user(waiting: &[Value]) -> Option<&str> {
    waiting.iter().find(|item| text(item, "type") == Some("user")).and_then(|item| text(item, "id"))
}
