//! What the engine's side of the connectors says and does beside the calls of the assistant (`McpLocationRuntime`,
//! `packages/util/src/codepuppy-mcp-runtime.ts`): the tasks a call goes on with in the background, the views a
//! connector has for a result with what these ask for, and the end of a connection. The engine keeps the tasks itself
//! and takes them up again by their id after a restart; here is only what it told of them last.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::EngineGeneration;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::managed::PendingReply;
use crate::multiplexer::RequestOutcome;
use crate::sidecar_wire::JsonDocument;

/// Whose a task is. The engine is told of it by all of this.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskOwner {
    /// Of the connector as it was set up when it took the task on.
    pub server_key: String,
    pub task_id: String,
    #[serde(rename = "sessionID")]
    pub session: String,
    #[serde(rename = "messageID")]
    pub message: String,
    /// The call it goes on after.
    #[serde(rename = "toolCallID")]
    pub call: String,
}

impl TaskOwner {
    /// What it is called here: no two tasks have the same.
    pub fn id(&self) -> String {
        format!("{}/{}", self.server_key, self.task_id)
    }
}

/// How far a task is, as its connector says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Working,
    InputRequired,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// Whether the connector can be asked how far it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskConnection {
    Connected,
    Reconnecting,
    NeedsAuth,
}

/// What a task made.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TaskArtifact {
    pub name: String,
    pub uri: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPresentation {
    /// How much of a hundred is done. `None` unless the connector counts it.
    #[serde(default, rename = "progress", deserialize_with = "percent")]
    pub percent: Option<u8>,
    pub result_summary: Option<String>,
    #[serde(default)]
    pub artifacts: Vec<TaskArtifact>,
}

/// A task a connector goes on with after the call that began it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorTask {
    pub owner: TaskOwner,
    pub status: TaskStatus,
    pub status_message: Option<String>,
    #[serde(rename = "transport")]
    pub connection: TaskConnection,
    /// The connector knows that the user wants it ended. It still says itself when it is.
    pub cancel_requested: bool,
    /// Counts what the engine that runs told of it.
    pub revision: u64,
    pub presentation: TaskPresentation,
    /// What the connector asked for that cannot be answered.
    pub input_error: Option<String>,
}

impl ConnectorTask {
    /// Whether it goes on where the engine cannot ask how far it is.
    pub fn is_out_of_reach(&self) -> bool {
        !self.status.is_over() && self.connection == TaskConnection::Reconnecting
    }
}

fn percent<'de, D: Deserializer<'de>>(from: D) -> Result<Option<u8>, D::Error> {
    #[derive(Deserialize)]
    struct Counted {
        completed: f64,
        total: f64,
    }
    let counted = Option::<Counted>::deserialize(from)?;
    let counted = counted.filter(|counted| counted.completed >= 0.0 && counted.total > 0.0);
    let share = counted.map(|counted| counted.completed / counted.total).filter(|share| *share <= 1.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(share.map(|share| (share * 100.0).floor() as u8))
}

/// What the engine says of its connectors by itself. The `directory` is the engine's name of the folder.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type")]
pub enum ConnectorNews {
    #[serde(rename = "mcp.task.changed")]
    TaskChanged { directory: String, task: Box<ConnectorTask> },
    /// The connection to one ended.
    #[serde(rename = "mcp.server.closed")]
    ServerClosed {
        directory: String,
        #[serde(rename = "serverKey")]
        server_key: String,
    },
    /// The engine closed the folder, and with it every connection it had there.
    #[serde(rename = "mcp.location.closed")]
    LocationClosed { directory: String },
}

/// Whose view it is that asks: of the call that brought it, at the connector it is of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewOwner {
    pub server_key: String,
    #[serde(rename = "sessionID")]
    pub session: String,
    #[serde(rename = "toolCallID")]
    pub call: String,
}

/// What the engine is asked about its connectors. The `directory` is its own name of a folder it has open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "op", rename_all_fields = "camelCase")]
pub enum ConnectorQuestion {
    /// The tasks of the chat, answered by a list of [`ConnectorTask`].
    #[serde(rename = "tasks.list")]
    Tasks {
        #[serde(rename = "sessionID")]
        session: String,
    },
    /// Has the connector end one. Done once the connector was told: the task says itself when it is over.
    #[serde(rename = "tasks.cancel")]
    CancelTask { owner: TaskOwner },
    /// The icons of the tools of `server`, which is what the engine calls the connector, answered by those of each tool by
    /// its name. One it does not know has none.
    #[serde(rename = "apps.toolIcons")]
    Icons { directory: String, server: String },
    /// The document of a view, answered by [`ViewDocument`], or by nothing for one that is none.
    #[serde(rename = "apps.resource")]
    View { directory: String, server_key: String, uri: String },
    /// Who may call a tool, answered by the names `model` and `app`, or by nothing where it is not known.
    #[serde(rename = "apps.toolVisibility")]
    WhoMayCall { directory: String, server_key: String, name: String },
    /// Calls a tool for a view: the user is asked as for any other call.
    #[serde(rename = "apps.callTool")]
    Call { directory: String, owner: ViewOwner, name: String, args: JsonDocument },
    #[serde(rename = "apps.readResource")]
    Read { directory: String, server_key: String, uri: String },
    /// What the view says of itself for the user's next message, instead of what it said before.
    #[serde(rename = "apps.modelContext")]
    TellAssistant {
        directory: String,
        #[serde(rename = "sessionID")]
        session: String,
        view_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        context: Option<JsonDocument>,
    },
}

/// The document of a view as its connector gives it.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewDocument {
    pub html: String,
    pub title: Option<String>,
    pub server_name: String,
    #[serde(default, rename = "csp")]
    pub origins: ViewOrigins,
}

/// Where a view says it goes: to be looked at before it may.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ViewOrigins {
    #[serde(rename = "connectDomains", deserialize_with = "addresses")]
    pub connect: Vec<String>,
    #[serde(rename = "resourceDomains", deserialize_with = "addresses")]
    pub resource: Vec<String>,
}

impl std::fmt::Debug for ViewDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ViewDocument({} bytes of {})", self.html.len(), self.server_name)
    }
}

/// A list of addresses. What is no text there stays as one nobody can go to, so that it counts as refused.
fn addresses<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(from)? {
        Value::Array(all) => all.iter().map(|one| one.as_str().unwrap_or_default().to_owned()).collect(),
        _ => Vec::new(),
    })
}

/// Why the engine did not do what it was asked.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConnectorFault {
    /// The user or a rule said no, the connector is gone, the folder is not open: `0` is for a log.
    #[error("{0}")]
    Refused(String),
    /// Whether it did is not known.
    #[error("the engine ended before it answered")]
    EngineLost,
}

/// A question on its way.
#[derive(Debug)]
pub struct AskedConnector(PendingReply);

impl AskedConnector {
    pub(crate) const fn new(reply: PendingReply) -> Self {
        Self(reply)
    }

    /// The answer, or `None` when `limit` passed first. Never on the thread that reads what the engine sends.
    pub fn wait(&self, limit: std::time::Duration) -> Option<Result<JsonDocument, ConnectorFault>> {
        #[derive(Deserialize)]
        struct Reply {
            ok: bool,
            #[serde(default)]
            value: JsonDocument,
            #[serde(default)]
            detail: String,
        }
        Some(match self.0.wait(limit)? {
            RequestOutcome::Ambiguous { .. } => Err(ConnectorFault::EngineLost),
            RequestOutcome::Replied { payload } => match serde_json::from_slice::<Reply>(&payload) {
                Ok(Reply { ok: true, value, .. }) => Ok(value),
                Ok(Reply { detail, .. }) => Err(ConnectorFault::Refused(detail)),
                Err(_) => Err(ConnectorFault::Refused(String::from("the answer was not understood"))),
            },
        })
    }

    /// Nobody waits any more: the engine stops what it does for it, and the question to the user with it.
    pub fn give_up(&self) {
        self.0.give_up();
    }
}

struct KnownTask {
    /// Of the engine that told of it: the next one counts from the start again.
    generation: EngineGeneration,
    task: ConnectorTask,
    /// The user wants it ended and the engine did not answer yet.
    is_ending: bool,
}

/// The tasks of every chat, as they were told of last.
#[derive(Default)]
pub struct TaskBook(BTreeMap<String, KnownTask>);

impl TaskBook {
    /// The engine of `generation` tells of `task`. Returns whether that is news: a list asked for earlier may come
    /// after what happened since.
    pub fn put(&mut self, generation: EngineGeneration, task: ConnectorTask) -> bool {
        let id = task.owner.id();
        let known = self.0.get(&id);
        if known.is_some_and(|known| {
            (generation, task.revision) < (known.generation, known.task.revision)
                || (generation == known.generation && task == known.task)
        }) {
            return false;
        }
        let is_ending = known.is_some_and(|known| known.is_ending && known.generation == generation);
        self.0.insert(id, KnownTask { generation, task, is_ending });
        true
    }

    /// Whether the task `id` was out of reach last ([`ConnectorTask::is_out_of_reach`]).
    pub fn is_out_of_reach(&self, id: &str) -> bool {
        self.0.get(id).is_some_and(|known| known.task.is_out_of_reach())
    }

    /// The tasks of the chat `session`.
    pub fn of(&self, session: &str) -> Vec<ConnectorTask> {
        let of_it = self.0.values().filter(|known| known.task.owner.session == session);
        let shown = |known: &KnownTask| ConnectorTask {
            cancel_requested: known.task.cancel_requested || known.is_ending,
            ..known.task.clone()
        };
        of_it.map(shown).collect()
    }

    /// The user wants the task `id` ended: whose it is, for telling the engine. `None` for one that is over, or that
    /// is being ended.
    pub fn end(&mut self, id: &str) -> Option<TaskOwner> {
        let known = self.0.get_mut(id)?;
        if known.is_ending || known.task.cancel_requested || known.task.status.is_over() {
            return None;
        }
        known.is_ending = true;
        Some(known.task.owner.clone())
    }

    /// The engine answered [`Self::end`] of the task `id`. Where it could not tell the connector, the task goes on and
    /// can be ended again.
    pub fn end_answered(&mut self, id: &str) {
        if let Some(known) = self.0.get_mut(id) {
            known.is_ending = false;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    fn told(value: serde_json::Value) -> ConnectorTask {
        serde_json::from_value(value).unwrap()
    }

    /// A task as `McpTasks.viewOf` (`packages/core/src/mcp/tasks.ts`) tells it.
    fn view(task: &str, session: &str, revision: u64) -> serde_json::Value {
        json!({
            "owner": { "serverKey": "k", "taskId": task, "sessionID": session, "messageID": "msg_1", "toolCallID": "c1" },
            "status": "working", "transport": "connected", "cancelRequested": false, "revision": revision,
            "presentation": { "title": "count", "serverName": "standin" },
        })
    }

    #[test]
    fn a_share_is_told_only_where_the_connector_counts() {
        let share = |progress: serde_json::Value| {
            let mut task = view("t", "ses_1", 1);
            task["presentation"]["progress"] = progress;
            told(task).presentation.percent
        };
        assert_eq!(share(json!({ "completed": 2, "total": 3 })), Some(66));
        assert_eq!(share(json!({ "completed": 0, "total": 7 })), Some(0));
        assert_eq!(share(json!({ "completed": 7, "total": 7 })), Some(100));
        for nothing in [json!(null), json!({ "completed": 1, "total": 0 }), json!({ "completed": 8, "total": 7 })] {
            assert_eq!(share(nothing.clone()), None, "{nothing}");
        }
        assert_eq!(told(view("t", "ses_1", 1)).presentation.percent, None);
    }

    #[test]
    fn a_task_is_as_it_was_told_of_last_whichever_engine_tells() {
        let (first, next) = (EngineGeneration::new(1), EngineGeneration::new(2));
        let mut book = TaskBook::default();
        assert!(book.put(first, told(view("t1", "ses_1", 4))));
        assert!(!book.put(first, told(view("t1", "ses_1", 3))), "a list asked for before that");
        assert!(!book.put(first, told(view("t1", "ses_1", 4))), "nothing new");
        assert!(book.put(first, told(view("t2", "ses_2", 0))));
        let revisions = |book: &TaskBook, session: &str| -> Vec<u64> {
            book.of(session).iter().map(|task| task.revision).collect()
        };
        assert_eq!((revisions(&book, "ses_1"), revisions(&book, "ses_2")), (vec![4], vec![0]));
        assert!(book.put(next, told(view("t1", "ses_1", 0))), "the engine of now counts from the start");
        assert!(!book.put(first, told(view("t1", "ses_1", 9))), "and the one before says nothing any more");
        assert_eq!(revisions(&book, "ses_1"), [0]);
    }

    #[test]
    fn a_task_that_goes_on_without_its_connector_is_out_of_reach_until_that_is_back_or_it_is_over() {
        let engine = EngineGeneration::new(1);
        let mut book = TaskBook::default();
        assert!(!book.is_out_of_reach("k/t1"), "nobody knows of it");
        for (revision, status, transport, is_out) in [
            (1, "working", "connected", false),
            (2, "working", "reconnecting", true),
            (3, "input_required", "reconnecting", true),
            (4, "working", "connected", false),
            (5, "completed", "reconnecting", false),
        ] {
            let mut task = view("t1", "ses_1", revision);
            (task["status"], task["transport"]) = (json!(status), json!(transport));
            assert!(book.put(engine, told(task)));
            assert_eq!(book.is_out_of_reach("k/t1"), is_out, "{status} {transport}");
        }
    }

    #[test]
    fn a_task_is_ended_once_and_again_only_where_that_did_not_work() {
        let engine = EngineGeneration::new(1);
        let mut book = TaskBook::default();
        book.put(engine, told(view("t1", "ses_1", 1)));
        let is_ending = |book: &TaskBook| book.of("ses_1")[0].cancel_requested;
        assert_eq!(book.end("k/t1").unwrap().task_id, "t1");
        assert!(is_ending(&book) && book.end("k/t1").is_none());
        book.put(engine, told(view("t1", "ses_1", 2)));
        assert!(is_ending(&book), "how far it is meanwhile does not take that back");
        book.end_answered("k/t1");
        assert!(!is_ending(&book) && book.end("k/t1").is_some(), "the connector was not reached");
        let mut over = view("t1", "ses_1", 3);
        over["status"] = json!("completed");
        book.put(engine, told(over));
        book.end_answered("k/t1");
        assert!(book.end("k/t1").is_none() && book.end("k/t9").is_none());
    }

    #[test]
    fn what_ends_is_told_of_by_the_connector_and_by_the_folder() {
        let news = |value: serde_json::Value| serde_json::from_value::<ConnectorNews>(value).unwrap();
        let closed = json!({ "type": "mcp.server.closed", "directory": "/work", "serverKey": "k" });
        assert_eq!(news(closed), ConnectorNews::ServerClosed { directory: "/work".into(), server_key: "k".into() });
        let closed = json!({ "type": "mcp.location.closed", "directory": "/work" });
        assert_eq!(news(closed), ConnectorNews::LocationClosed { directory: "/work".into() });
        let changed = json!({ "type": "mcp.task.changed", "directory": "/work", "task": view("t1", "ses_1", 1) });
        let ConnectorNews::TaskChanged { task, .. } = news(changed) else { panic!() };
        assert_eq!(task.owner.id(), "k/t1");
    }
}
