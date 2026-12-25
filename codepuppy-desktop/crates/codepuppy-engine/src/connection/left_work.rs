//! What an engine that is gone left behind: the calls it was working on, and the subagents and commands its chats went
//! on without. Ours takes none of it up again by itself (`docs/design/2026-11-08-1662-opencode2-rulings.md`, N1), and
//! what it started may outlive it. So every later engine lists the work as running for ever, and says of the calls only
//! that they were interrupted. What became of them is unknown until somebody looks.
//!
//! A chat that waited for such work was cut off. The model, which was told to wait for it and not to ask, hears of it
//! with the next message.

use std::sync::Mutex;

use codepuppy_contracts::entities::SessionId;
use serde_json::{Value, json};

use super::EngineConnectionHandle;
use super::history::{EngineReadError, TURN_PAGE, open_turn, read_active, read_inbox, read_list, read_messages};
use crate::client::EngineRequest;
use crate::client::wire::lock;
use crate::session_shapes::text;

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
        let began = entry.get("time")?.get("started")?.as_u64()?;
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

    /// About the calls of the answer `message` that had begun and have no end.
    fn on_calls(message: &Value) -> Option<Self> {
        let content = message.get("content")?.as_array()?;
        let begun = content.iter().filter(|part| part.pointer("/state/status") == Some(&Value::from("running")));
        let tools: Vec<_> = begun.filter_map(|call| text(call, "name")).collect();
        let id = text(message, "id").filter(|_| !tools.is_empty())?;
        Some(Self {
            id: format!("msg_left_{}", id.trim_start_matches("msg_")),
            text: format!(
                "<system-update>\n\
                 The engine ended while calls of your last step ran: {}. That they were interrupted is all it says, and \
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

/// Whether a chat waits for the end of the background work `entry`: not where the user goes on using it.
pub(super) fn is_awaited(entry: &Value) -> bool {
    entry.get("persistent") != Some(&Value::Bool(true))
}

/// What the engine of a connection found left as it started.
#[derive(Debug, Default)]
pub(super) struct Left(Mutex<Vec<LeftWork>>);

impl EngineConnectionHandle {
    /// Notes what was left. To be asked before this engine is given anything to do: whatever it lists then was begun by
    /// one that is gone. Unread, it counts as running, as the engine says.
    pub(crate) fn look_for_left_work(&self) {
        let request = EngineRequest::get(&["api", "experimental", "job"]).query("status", "running");
        let left = |entry: &Value| {
            let session = text(entry, "sessionID")?.to_owned();
            Some(LeftWork { session, note: Note::on_work(entry)?, is_awaited: is_awaited(entry), is_told: false })
        };
        if let Ok(listed) = read_list(self, &request) {
            *lock(&self.inner.left.0) = listed.iter().filter_map(left).collect();
        }
    }

    /// Whether nobody goes on with the background work `entry` any more, whatever the engine says.
    pub(super) fn is_left(&self, entry: &Value) -> bool {
        Note::on_work(entry).is_some_and(|note| lock(&self.inner.left.0).iter().any(|work| work.note == note))
    }

    /// Whether `session` waits for something that will not come, and none of its `messages` says so.
    pub(super) fn waits_in_vain(&self, session: &SessionId, messages: &[Value]) -> bool {
        let is_told = |note: &Note| messages.iter().any(|message| text(message, "id") == Some(&note.id));
        lock(&self.inner.left.0)
            .iter()
            .any(|work| work.is_awaited && work.session == session.as_str() && !is_told(&work.note))
    }

    /// What `session`, which `info` describes, was not told yet of the calls and the work an engine left there. Nothing
    /// while something runs there: that was told as it began.
    fn untold(&self, session: &SessionId, info: &Value) -> Result<Vec<Note>, EngineReadError> {
        let left = lock(&self.inner.left.0);
        let due = left.iter().filter(|work| work.session == session.as_str() && !work.is_told);
        let mut notes: Vec<Note> = due.map(|work| work.note.clone()).collect();
        drop(left);
        let is_open = open_turn(info).is_some();
        if (notes.is_empty() && !is_open) || read_active(self, session)? {
            return Ok(Vec::new());
        }
        if is_open {
            let (messages, _) = read_messages(self, session, TURN_PAGE, None)?;
            notes.extend(messages.iter().filter_map(Note::on_calls));
        }
        Ok(notes)
    }

    /// Tells `session`, which `info` describes, what became of the calls and the work an engine left there: the notes
    /// wait for the next message, which has to steer to go to the model in one go with them. What waits there now, them
    /// included; `None` when there is nothing to tell.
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
        if !waiting.iter().any(|item| notes.iter().any(|note| text(item, "id") == Some(&note.id))) {
            let mut left = lock(&self.inner.left.0);
            left.iter_mut().filter(|work| notes.contains(&work.note)).for_each(|work| work.is_told = true);
            return Ok(None);
        }
        Ok(Some(waiting))
    }

    /// `session`, which `info` describes, is about to work without a message, and then nothing says any more that a turn
    /// there was cut off: what is to be told of it is kept for the next message.
    pub(crate) fn keep_left_work(&self, session: &SessionId, info: &Value) -> Result<(), EngineReadError> {
        let notes = self.untold(session, info)?;
        let mut left = lock(&self.inner.left.0);
        for note in notes {
            if !left.iter().any(|work| work.note == note) {
                let session = session.as_str().to_owned();
                left.push(LeftWork { session, note, is_awaited: false, is_told: false });
            }
        }
        Ok(())
    }
}

/// The message of the user that goes out next of what is `waiting`.
pub(crate) fn next_of_user(waiting: &[Value]) -> Option<&str> {
    waiting.iter().find(|item| text(item, "type") == Some("user")).and_then(|item| text(item, "id"))
}
