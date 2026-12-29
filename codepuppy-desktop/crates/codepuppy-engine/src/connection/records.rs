//! A whole chat as the engine keeps it, and how full the context of its model is.

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, PartId, SessionId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_platform::network::cloud::attachment::attachment_bytes;
use codepuppy_session::record::{ChatRecord, ContextReading, ContextShare, RecordEntry, RecordPart};
use serde_json::{Value, json};

use super::EngineConnectionHandle;
use super::history::{EngineReadError, at, read, read_list};
use crate::client::EngineRequest;
use crate::session_shapes::{file_of, given_of, text};

/// Reads pictures and videos for the application itself: to the user it is no connector.
const VIDEO_SERVER: &str = "codepuppy-video";

fn number(value: &Value, path: &str) -> u64 {
    value.pointer(path).and_then(Value::as_u64).unwrap_or_default()
}

fn list<'a>(value: &'a Value, field: &str) -> impl Iterator<Item = &'a Value> {
    value.get(field).and_then(Value::as_array).into_iter().flatten()
}

fn share(bucket: &Value) -> Option<ContextShare> {
    let item = |item: &Value| Some((text(item, "label")?.to_owned(), number(item, "/tokens")));
    Some(ContextShare {
        kind: text(bucket, "id")?.to_owned(),
        tokens: number(bucket, "/tokens"),
        items: list(bucket, "items").filter_map(item).collect(),
    })
}

fn entry(message: &Value) -> Option<RecordEntry> {
    let part = |part: &Value| match text(part, "type")? {
        "text" => Some(RecordPart::Text(text(part, "text")?.to_owned())),
        "tool" => Some(RecordPart::Tool(text(part, "name")?.to_owned())),
        _ => None,
    };
    match text(message, "type")? {
        "user" => Some(RecordEntry::User(text(message, "text")?.to_owned())),
        "assistant" => Some(RecordEntry::Answer {
            parts: list(message, "content").filter_map(part).collect(),
            input: number(message, "/tokens/input"),
            output: number(message, "/tokens/output"),
        }),
        _ => None,
    }
}

impl EngineConnectionHandle {
    /// What the context of `session` holds, which works in `directory`.
    pub fn context_of(
        &self,
        session: &SessionId,
        directory: &CanonicalDirectory,
    ) -> Result<ContextReading, EngineReadError> {
        let folder = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        let path = ["api", "experimental", "session", session.as_str(), "context", "usage"];
        let answer = read(self, &at(EngineRequest::get(&path), Some(&folder)))?;
        let usage = answer.get("data").ok_or(EngineReadError::Malformed)?;
        let is_connected =
            |server: &&Value| server.pointer("/status/status").and_then(Value::as_str) == Some("connected");
        // The chat is as full as it is when the connectors do not answer.
        let servers = read_list(self, &at(EngineRequest::get(&["api", "mcp"]), Some(&folder))).unwrap_or_default();
        let servers = servers.iter().filter(is_connected);
        let servers = servers.filter(|server| text(server, "name") != Some(VIDEO_SERVER));
        let named = |server: &Value| {
            let title = text(server, "title").filter(|title| !title.is_empty());
            Some(title.or_else(|| text(server, "name"))?.to_owned())
        };
        Ok(ContextReading {
            measured: number(usage, "/window/measured"),
            limit: number(usage, "/window/limit"),
            shares: list(usage, "buckets").filter_map(share).collect(),
            connectors: servers.filter_map(named).collect(),
        })
    }

    /// What was in the file `part` of `message` as it went out in `session`. `None` when the engine has it no more, and
    /// for a file of more than `limit` bytes.
    pub fn sent_file(
        &self,
        session: &SessionId,
        message: &MessageId,
        part: &PartId,
        limit: u64,
    ) -> Result<Option<Vec<u8>>, EngineReadError> {
        let stored = self.stored_message(session, message)?;
        let data = file_of(&stored, part).and_then(|file| text(file, "data"));
        Ok(data.and_then(|data| attachment_bytes(&format!("data:;base64,{data}"), limit)))
    }

    /// What is in the file that stands at `index` in the answer of `call`, which belongs to `message` of `session`.
    /// `None` when the engine has it no more, and for a file of more than `limit` bytes.
    pub fn given_file(
        &self,
        session: &SessionId,
        message: &MessageId,
        (call, index): (&PartId, usize),
        limit: u64,
    ) -> Result<Option<Vec<u8>>, EngineReadError> {
        let stored = self.stored_message(session, message)?;
        let address = given_of(&stored, call, index).and_then(|file| text(file, "uri"));
        // It carries what is in it. What lies at an address by now may be another file.
        let address = address.filter(|address| address.starts_with("data:"));
        Ok(address.and_then(|address| attachment_bytes(address, limit)))
    }

    fn stored_message(&self, session: &SessionId, message: &MessageId) -> Result<Value, EngineReadError> {
        let path = ["api", "session", session.as_str(), "message", message.as_str()];
        let mut answer = read(self, &EngineRequest::get(&path))?;
        answer.get_mut("data").map(Value::take).ok_or(EngineReadError::Malformed)
    }

    /// The whole of `session`, to look at and as the document the engine gives out of it.
    pub fn chat_record(&self, session: &SessionId) -> Result<(ChatRecord, String), EngineReadError> {
        let answer = read(self, &EngineRequest::get(&["api", "experimental", "session", session.as_str(), "export"]))?;
        let data = answer.get("data").ok_or(EngineReadError::Malformed)?;
        let (Some(info), Some(messages)) = (data.get("info"), data.get("messages")) else {
            return Err(EngineReadError::Malformed);
        };
        let at = |path: &str| {
            let millis = info.pointer(path).and_then(Value::as_f64).unwrap_or_default();
            UtcTimestamp::from_epoch_millis(millis as i64)
        };
        let title = text(info, "title").filter(|title| !title.is_empty());
        let record = ChatRecord {
            title: title.unwrap_or(session.as_str()).to_owned(),
            started_at: at("/time/created"),
            updated_at: at("/time/updated"),
            entries: list(data, "messages").filter_map(entry).collect(),
        };
        let document = json!({ "session": info, "messages": messages });
        let document = serde_json::to_string_pretty(&document).map_err(|_| EngineReadError::Malformed)?;
        Ok((record, document))
    }
}
