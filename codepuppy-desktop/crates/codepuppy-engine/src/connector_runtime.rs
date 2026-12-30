//! What the engine's side of the connectors says and does beside the calls of the assistant (`McpLocationRuntime`,
//! `packages/util/src/codepuppy-mcp-runtime.ts`): the tasks a call goes on with in the background, the views a
//! connector has for a result with what these ask for, and the end of a connection. The engine keeps the tasks itself
//! and takes them up again by their id after a restart; here is only what it told of them last. Who goes and asks it,
//! when and in which order stands in [`work`].

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{EngineGeneration, SessionId};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::managed::PendingReply;
use crate::multiplexer::RequestOutcome;
use crate::sidecar_wire::JsonDocument;

pub mod work;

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
    /// Nobody has it any more, so what became of it is not known: it was in a program that ended, or was kept only for so
    /// long. It counts as failed.
    #[serde(default, rename = "lost")]
    pub is_lost: bool,
    /// How often its connector refused to end it although it has it. It goes on, and the user can ask for that again.
    #[serde(default)]
    pub cancel_refusals: u64,
    /// How far the user's wish to end it is, which the engine does not tell.
    #[serde(skip)]
    pub end: TaskEnd,
}

/// How the user's wish to end a task stands until its connector knows of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskEnd {
    /// There is none, or the connector knows ([`ConnectorTask::cancel_requested`]).
    #[default]
    Settled,
    /// The connector is told as soon as it can be, by whichever engine runs then.
    Wanted,
    /// It could not be told so far. The user can ask for it again, and it is told all the same once it can be. Or it was
    /// told and refused ([`ConnectorTask::cancel_refusals`]): then it is asked again only where the user says so.
    Failed,
}

/// How a task stands, for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStanding {
    Working,
    NeedsInput,
    Reconnecting,
    NeedsSignIn,
    /// The user ended it, and the connector did not say yet that it is over.
    Cancelling,
    /// The user wanted it ended, and nobody could tell the connector.
    NotCancelled,
    Done,
    Failed,
    Cancelled,
    /// Nobody has it any more ([`ConnectorTask::is_lost`]).
    Lost,
}

impl ConnectorTask {
    /// How it stands. What is over is over, whatever the connection is; of what goes on, the first that the user should
    /// know.
    pub fn standing(&self) -> TaskStanding {
        match (self.status, self.connection) {
            (TaskStatus::Completed, _) => TaskStanding::Done,
            (TaskStatus::Failed, _) if self.is_lost => TaskStanding::Lost,
            (TaskStatus::Failed, _) => TaskStanding::Failed,
            (TaskStatus::Cancelled, _) => TaskStanding::Cancelled,
            _ if self.cancel_requested => TaskStanding::Cancelling,
            _ if self.end == TaskEnd::Failed => TaskStanding::NotCancelled,
            // A wish the connector does not know of waits for it, and the user sees why.
            (TaskStatus::InputRequired, _) if self.end == TaskEnd::Settled => TaskStanding::NeedsInput,
            (_, TaskConnection::Reconnecting) => TaskStanding::Reconnecting,
            (_, TaskConnection::NeedsAuth) => TaskStanding::NeedsSignIn,
            (_, TaskConnection::Connected) if self.end == TaskEnd::Wanted => TaskStanding::Cancelling,
            (_, TaskConnection::Connected) => TaskStanding::Working,
        }
    }

    /// Whether the user wants it ended, whatever that waits for.
    pub fn is_ending(&self) -> bool {
        self.cancel_requested || self.end == TaskEnd::Wanted
    }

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
    /// Whether the service of `server` confirmed that it took back what the last sign-out there was from.
    #[serde(rename = "servers.isTakenBack")]
    IsTakenBack { directory: String, server: String },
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
    pub fn wait(&self, limit: Duration) -> Option<Result<JsonDocument, ConnectorFault>> {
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

    /// The answer, waited for as long as `is_wanted`: then it is given up. `None` where the engine did not do it, whyever.
    pub fn wait_while(&self, is_wanted: impl Fn() -> bool) -> Option<JsonDocument> {
        while is_wanted() {
            if let Some(answer) = self.wait(LOOKS) {
                return answer.ok();
            }
        }
        self.give_up();
        None
    }

    /// Nobody waits any more: the engine stops what it does for it, and the question to the user with it.
    pub fn give_up(&self) {
        self.0.give_up();
    }
}

/// How often who waits for an answer looks whether it is still wanted.
pub const LOOKS: Duration = Duration::from_millis(500);
/// How many [`LOOKS`] pass before each time a new engine is asked about a connector: it gets those of the user only after
/// it began.
const PATIENCE: [u32; 5] = [0, 1, 2, 4, 8];
/// For how long an engine is a new one.
const NEW: Duration = Duration::from_secs(15);

/// The engine that runs, and since when it is known to.
#[derive(Clone, Copy, Debug, Default)]
pub struct KnownEngine(Option<(EngineGeneration, Instant)>);

impl KnownEngine {
    /// `runs` is the one that runs at `now`.
    pub fn is(&mut self, runs: Option<EngineGeneration>, now: Instant) {
        if self.0.map(|(of, _)| of) != runs {
            self.0 = runs.map(|runs| (runs, now));
        }
    }

    /// How many [`LOOKS`] pass before the engine of `generation` is asked at `now` what brought nothing `asked` times.
    /// `None` when that is its answer: it is not new any more, or was asked for long enough.
    pub fn asks(&self, generation: EngineGeneration, asked: usize, now: Instant) -> Option<u32> {
        let is_new = self.0.is_none_or(|(of, since)| of != generation || now.saturating_duration_since(since) < NEW);
        PATIENCE.get(asked).copied().filter(|_| asked == 0 || is_new)
    }
}

/// How often it is tried to end a task before the user hears that it does not work, where nobody says why: its connector
/// may be away for a moment. No engine is started for it after that. What the user wants stands.
const MOST_TRIES: u32 = 5;

/// Something an engine is to be asked for the sake of the tasks. It counts as asked for from the moment it is handed out,
/// so it is handed out once. Where nobody can go for it that is said ([`TaskBook::nobody_goes`]), and then it is as due as
/// before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskErrand {
    /// Which tasks `chat` has.
    List { engine: EngineGeneration, chat: SessionId },
    /// The connector the task `id` goes on at is to run in the folder the engine calls `directory`.
    Reach { engine: EngineGeneration, directory: String, server_key: String, id: String },
    /// What is due for the task `id`, which the user wants ended.
    End { id: String, step: EndStep },
}

/// After how long an engine that did not say which tasks a chat has is asked once more, by whoever looks at the chat.
const ASKED_AGAIN: Duration = Duration::from_secs(10);

/// What is to be done now for a task the user wants ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndStep {
    /// The engine that has it is asked to tell its connector ([`TaskBook::end_answered`]).
    Tell { engine: EngineGeneration, owner: TaskOwner },
    /// The engine that had it is gone: one takes up the tasks of the chat `session` ([`TaskBook::is_taken_up`]).
    TakeUp { session: String },
}

struct KnownTask {
    /// Of the engine that told of it: the next one counts from the start again.
    generation: EngineGeneration,
    task: ConnectorTask,
    /// The user wants it ended and its connector does not know, however often that was tried.
    is_to_end: bool,
    /// What they are told of that.
    end: TaskEnd,
    /// The engine was not asked for it since the connector could be reached last.
    is_due: bool,
    /// The engine is asked for it now.
    is_asked: bool,
    /// An engine is on its way that takes it up.
    is_awaited: bool,
    /// How often an engine took it up or was asked in vain, since the user asked for it last.
    tries: u32,
    /// The engine that ran as one was to take it up last.
    taker: Option<EngineGeneration>,
}

impl KnownTask {
    /// It was tried once more to end it.
    fn is_tried(&mut self) {
        self.tries += 1;
        if self.is_worn_out() && self.is_to_end {
            self.end = TaskEnd::Failed;
        }
    }

    const fn is_worn_out(&self) -> bool {
        self.tries >= MOST_TRIES
    }
}

/// The tasks of every chat, as they were told of last, and which of them the user wants ended.
#[derive(Default)]
pub struct TaskBook {
    tasks: BTreeMap<String, KnownTask>,
    /// The engines that were asked for the tasks of a chat, and from when on one that did not say is asked once more.
    read: BTreeMap<(EngineGeneration, String), Option<Instant>>,
    /// The connectors that were to run for a task of theirs, by the engine and the engine's name for them.
    reached: BTreeSet<(EngineGeneration, String)>,
    /// What counts as asked for in these two although nobody could go for it.
    owed: Vec<TaskErrand>,
}

impl TaskBook {
    /// The engine of `generation` tells of `task`. Returns whether that is news: a list asked for earlier may come
    /// after what happened since.
    pub fn put(&mut self, generation: EngineGeneration, task: ConnectorTask) -> bool {
        let id = task.owner.id();
        let known = self.tasks.get(&id);
        if known.is_some_and(|known| {
            (generation, task.revision) < (known.generation, known.task.revision)
                || (generation == known.generation && task == known.task)
        }) {
            return false;
        }
        let is_there = task.connection == TaskConnection::Connected;
        let is_settled = task.cancel_requested || task.status.is_over();
        // Asked again at once it would say the same, so the user hears of it and decides.
        let is_refused = known.is_some_and(|known| {
            let is_more = task.cancel_refusals > known.task.cancel_refusals;
            known.is_to_end && known.generation == generation && is_more
        });
        let next = match known {
            // What the user wants of it stands, whichever engine has it.
            Some(known) => KnownTask {
                is_to_end: known.is_to_end && !is_settled && !is_refused,
                end: match (is_settled, is_refused) {
                    (true, _) => TaskEnd::Settled,
                    (false, true) => TaskEnd::Failed,
                    // That it was refused is said until the task goes on to something else.
                    (false, false) if !known.is_to_end && task.status != known.task.status => TaskEnd::Settled,
                    (false, false) => known.end,
                },
                is_due: known.is_due
                    || (is_there
                        && (known.generation != generation || known.task.connection != TaskConnection::Connected)),
                is_asked: known.is_asked,
                is_awaited: known.is_awaited,
                tries: known.tries,
                taker: known.taker,
                generation,
                task,
            },
            None => KnownTask {
                generation,
                task,
                is_to_end: false,
                end: TaskEnd::Settled,
                is_due: true,
                is_asked: false,
                is_awaited: false,
                tries: 0,
                taker: None,
            },
        };
        self.tasks.insert(id, next);
        true
    }

    /// Whether the engine of `generation` told of the task `id`, or one that came after it.
    pub fn is_of(&self, id: &str, generation: EngineGeneration) -> bool {
        self.tasks.get(id).is_some_and(|known| known.generation >= generation)
    }

    /// The engine to ask for the tasks of the chat `session` at `now`: the one that `runs`, once, unless it did not say.
    pub fn reads(&mut self, session: &str, runs: Option<EngineGeneration>, now: Instant) -> Option<EngineGeneration> {
        let engine = runs?;
        self.read.retain(|(of, _), _| *of == engine);
        let due = self.read.entry((engine, session.to_owned())).or_insert(Some(now));
        due.take_if(|due| *due <= now).map(|_| engine)
    }

    /// `engine` was asked for the tasks of `chat` and did not say which those are, by `now`: that is no answer.
    pub fn did_not_say(&mut self, chat: &SessionId, engine: EngineGeneration, now: Instant) {
        if let Some(due) = self.read.get_mut(&(engine, chat.as_str().to_owned())) {
            *due = Some(now + ASKED_AGAIN);
        }
    }

    /// Whether the connector of `task` is to run for it now: the engine of `generation` has the task and no connection to
    /// the connector, which was not asked for yet. A new engine starts a connector only when it is used, and does not
    /// take the task for a use: without this the user would hear nothing of it before the assistant calls that connector
    /// again. One the user turned off stays off.
    pub fn reaches(&mut self, generation: EngineGeneration, task: &ConnectorTask) -> bool {
        if !task.is_out_of_reach() {
            return false;
        }
        self.reached.retain(|(of, _)| *of == generation);
        self.reached.insert((generation, task.owner.server_key.clone()))
    }

    /// Whether the task `id` was out of reach last ([`ConnectorTask::is_out_of_reach`]).
    pub fn is_out_of_reach(&self, id: &str) -> bool {
        self.tasks.get(id).is_some_and(|known| known.task.is_out_of_reach())
    }

    /// The tasks of the chat `session`.
    pub fn of(&self, session: &str) -> Vec<ConnectorTask> {
        let of_it = self.tasks.values().filter(|known| known.task.owner.session == session);
        of_it.map(|known| ConnectorTask { end: known.end, ..known.task.clone() }).collect()
    }

    /// The user wants the task `id` ended. That stands until its connector knows ([`Self::end_step`]). Returns whether it is
    /// news: one that is over cannot be ended, and of one they want ended already that is known.
    pub fn end(&mut self, id: &str) -> bool {
        let Some(known) = self.tasks.get_mut(id) else { return false };
        if known.end == TaskEnd::Wanted || known.task.cancel_requested || known.task.status.is_over() {
            return false;
        }
        (known.is_to_end, known.end, known.is_due, known.tries) = (true, TaskEnd::Wanted, true, 0);
        true
    }

    /// What is to be done now, while the engine `runs`, for the task `id` that the user wants ended: the engine is asked
    /// for it once each time the connector can be reached again, and where the one that had the task is gone another takes
    /// it up. That one is started for it only so often; after that, each that runs all the same takes it up once. It is
    /// taken to be done from now on.
    pub fn end_step(&mut self, id: &str, runs: Option<EngineGeneration>) -> Option<EndStep> {
        let known = self.tasks.get_mut(id).filter(|known| known.is_to_end && !known.is_asked)?;
        let owner = known.task.owner.clone();
        if runs == Some(known.generation) {
            known.is_asked = std::mem::take(&mut known.is_due);
            return known.is_asked.then_some(EndStep::Tell { engine: known.generation, owner });
        }
        let is_over = known.is_worn_out() && (runs.is_none() || runs == known.taker);
        if known.is_awaited || is_over {
            return None;
        }
        (known.is_awaited, known.taker) = (true, runs);
        Some(EndStep::TakeUp { session: owner.session })
    }

    /// [`Self::end_step`] for whoever goes and does it.
    pub fn end_errand(&mut self, id: &str, runs: Option<EngineGeneration>) -> Option<TaskErrand> {
        self.end_step(id, runs).map(|step| TaskErrand::End { id: id.to_owned(), step })
    }

    /// What is due without anybody asking for it, while the engine `runs` or none does: what nobody could go for so far, and
    /// what the user wants of the tasks whose engine is gone. An engine that is gone owes nothing: the next one is asked
    /// anew.
    pub fn due(&mut self, runs: Option<EngineGeneration>) -> Vec<TaskErrand> {
        let mut due = Vec::new();
        for errand in std::mem::take(&mut self.owed) {
            let is_owed = match &errand {
                TaskErrand::List { engine, .. } => runs == Some(*engine),
                TaskErrand::Reach { engine, id, .. } => runs == Some(*engine) && self.is_out_of_reach(id),
                TaskErrand::End { .. } => false,
            };
            match errand {
                errand if is_owed => due.push(errand),
                // Nobody went for it and nobody has to: it does not count as asked for either.
                TaskErrand::List { engine, chat } => _ = self.read.remove(&(engine, chat.as_str().to_owned())),
                TaskErrand::Reach { engine, server_key, .. } => _ = self.reached.remove(&(engine, server_key)),
                TaskErrand::End { .. } => {}
            }
        }
        let left = self.left_behind(runs);
        due.extend(left.iter().filter_map(|id| self.end_errand(id, runs)));
        due
    }

    /// Nobody could go for `errand`: it is due with the next look at that ([`Self::due`]). Returns whether that is news for
    /// the user: who waits for the end of a task hears that it does not work now.
    pub fn nobody_goes(&mut self, errand: TaskErrand) -> bool {
        let TaskErrand::End { id, .. } = &errand else {
            self.owed.push(errand);
            return false;
        };
        let end = |book: &Self| book.tasks.get(id).map(|known| known.end);
        let said = end(self);
        self.end_failed(id);
        end(self) != said
    }

    /// The tasks the user wants ended whose engine is gone, now that the engine `runs` or none does.
    pub fn left_behind(&self, runs: Option<EngineGeneration>) -> Vec<String> {
        let is_left = |known: &KnownTask| known.is_to_end && runs != Some(known.generation);
        self.tasks.iter().filter(|(_, known)| is_left(known)).map(|(id, _)| id.clone()).collect()
    }

    /// The engine answered what [`EndStep::Tell`] asked: whether it told the connector. Where it could not, the wish stands
    /// until the connector is back. One that ended meanwhile stays as it ended.
    pub fn end_answered(&mut self, id: &str, is_told: bool) {
        let Some(known) = self.tasks.get_mut(id) else { return };
        known.is_asked = false;
        if is_told {
            (known.is_to_end, known.end) = (false, TaskEnd::Settled);
            known.task.cancel_requested |= !known.task.status.is_over();
        } else {
            known.is_tried();
        }
    }

    /// Whoever was to take up the task `id` is done. `answered` is the engine that said which tasks it has: where this one
    /// is none of them nobody follows it any more and it is over, unless an engine tells of it after all. `None` where the
    /// engine was lost before it said so, or none could be asked: that says nothing of the task, and the wish stands for
    /// the next one.
    pub fn is_taken_up(&mut self, id: &str, answered: Option<EngineGeneration>) {
        let is_unknown = answered.is_some_and(|engine| !self.is_of(id, engine));
        let Some(known) = self.tasks.get_mut(id) else { return };
        known.is_awaited = false;
        known.is_tried();
        if is_unknown && known.is_to_end {
            (known.is_to_end, known.end) = (false, TaskEnd::Settled);
            let task = &mut known.task;
            (task.status, task.status_message, task.is_lost) = (TaskStatus::Failed, None, true);
        }
    }

    /// Nobody could go and do what [`Self::end_step`] said. The user hears that, and it is due again.
    pub fn end_failed(&mut self, id: &str) {
        if let Some(known) = self.tasks.get_mut(id).filter(|known| known.is_to_end) {
            (known.is_due, known.is_asked, known.is_awaited, known.taker) = (true, false, false, None);
            known.is_tried();
            known.end = TaskEnd::Failed;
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

    /// The task `t1` as it is told of at `revision`, with its connector there or away.
    fn seen(revision: u64, transport: &str) -> ConnectorTask {
        let mut task = view("t1", "ses_1", revision);
        task["transport"] = json!(transport);
        told(task)
    }

    /// A new engine gets the connectors of the user only after it began: what brought nothing is asked again after 0, 1,
    /// 2, 4 and 8 looks. One that runs for a while means what it says.
    #[test]
    fn a_new_engine_is_asked_again_for_a_while_and_one_that_is_not_new_once() {
        let (engine, start) = (EngineGeneration::new(1), Instant::now());
        let mut known = KnownEngine::default();
        let waits = |known: &KnownEngine, now: Instant| -> Vec<u32> {
            (0..7).map_while(|asked| known.asks(engine, asked, now)).collect()
        };
        let (all, once) = (vec![0, 1, 2, 4, 8], vec![0]);
        assert_eq!(waits(&known, start), all, "nobody has seen it yet");
        known.is(Some(engine), start);
        assert_eq!(waits(&known, start), all);
        known.is(Some(engine), start + NEW);
        assert_eq!(waits(&known, start + NEW), once, "it is the same one");
        known.is(None, start + NEW);
        known.is(Some(engine), start + NEW);
        assert_eq!(waits(&known, start + NEW), all);
        known.is(Some(engine.next()), start);
        assert_eq!(waits(&known, start + NEW), all, "another one runs, and this one is on its way");
    }

    #[test]
    fn an_engine_is_asked_once_for_the_tasks_of_a_chat_and_once_for_a_connector_that_is_away() {
        let (first, next) = (EngineGeneration::new(1), EngineGeneration::new(2));
        let mut book = TaskBook::default();
        let now = Instant::now();
        assert_eq!(book.reads("ses_1", None, now), None);
        assert_eq!([(); 2].map(|()| book.reads("ses_1", Some(first), now)), [Some(first), None]);
        assert_eq!(book.reads("ses_2", Some(first), now), Some(first));
        assert_eq!(book.reads("ses_1", Some(next), now), Some(next), "the next one has them as well");

        assert!(!book.reaches(first, &seen(1, "connected")));
        let away = seen(2, "reconnecting");
        assert_eq!([(); 2].map(|()| book.reaches(first, &away)), [true, false]);
        let mut other = view("t2", "ses_2", 1);
        other["transport"] = json!("reconnecting");
        assert!(!book.reaches(first, &told(other.clone())), "another task of the same connector");
        other["owner"]["serverKey"] = json!("other");
        assert!(book.reaches(first, &told(other)));
        assert!(book.reaches(next, &away));
    }

    /// Red where a chat counts as asked for although nobody went, or although the engine said nothing: its tasks would never
    /// be shown while that engine runs.
    #[test]
    fn a_list_nobody_could_ask_for_is_due_at_once_and_one_the_engine_did_not_give_after_a_while() {
        let (first, next) = (EngineGeneration::new(1), EngineGeneration::new(2));
        let (chat, now) = (SessionId::new("ses_1").unwrap(), Instant::now());
        let mut book = TaskBook::default();
        assert_eq!(book.reads("ses_1", Some(first), now), Some(first));
        let list = TaskErrand::List { engine: first, chat: chat.clone() };
        for _ in 0..2 {
            assert!(!book.nobody_goes(list.clone()), "the user hears nothing of it");
            assert_eq!(book.reads("ses_1", Some(first), now), None, "it is not due twice");
            assert_eq!(book.due(Some(first)), std::slice::from_ref(&list));
        }
        assert!(book.due(Some(first)).is_empty(), "somebody goes this time");
        book.did_not_say(&chat, first, now);
        let late = now + ASKED_AGAIN;
        assert_eq!(book.reads("ses_1", Some(first), late - Duration::from_millis(1)), None, "not with every frame");
        assert_eq!([(); 2].map(|()| book.reads("ses_1", Some(first), late)), [Some(first), None]);

        // Another engine runs before anybody could go: that one is asked, and nobody goes for the first any more.
        book.nobody_goes(list);
        assert!(book.due(Some(next)).is_empty());
        assert_eq!(book.reads("ses_1", Some(next), late), Some(next));
        book.did_not_say(&chat, first, late);
        assert_eq!(book.reads("ses_1", Some(next), late + ASKED_AGAIN), None, "the first says nothing of it");
    }

    /// Red where a connector counts as called although nobody went: nobody looks for that again, so its task would stand
    /// still for as long as the engine runs.
    #[test]
    fn a_connector_nobody_could_call_for_its_task_is_called_with_the_next_look() {
        let (engine, away) = (EngineGeneration::new(1), seen(2, "reconnecting"));
        let (id, server_key) = (away.owner.id(), away.owner.server_key.clone());
        let errand = TaskErrand::Reach { engine, directory: String::from("/work"), server_key, id };
        let mut book = TaskBook::default();
        assert!(book.reaches(engine, &away) && book.put(engine, away.clone()));
        for _ in 0..2 {
            assert!(!book.nobody_goes(errand.clone()));
            assert!(!book.reaches(engine, &away), "it is not due twice");
            assert_eq!(book.due(Some(engine)), std::slice::from_ref(&errand));
        }
        assert!(book.due(Some(engine)).is_empty(), "somebody goes this time");

        // It comes back by itself before anybody could go, and goes once more: it is called then.
        book.nobody_goes(errand.clone());
        book.put(engine, seen(3, "connected"));
        assert!(book.due(Some(engine)).is_empty() && book.due(Some(engine)).is_empty());
        let away = seen(4, "reconnecting");
        assert!(book.reaches(engine, &away) && book.put(engine, away));
        // Its engine ends before anybody could go. The next one tells of the task itself.
        book.nobody_goes(errand);
        assert!(book.due(None).is_empty() && book.due(Some(engine.next())).is_empty());
        assert!(book.reaches(engine.next(), &seen(5, "reconnecting")));
    }

    #[test]
    fn a_task_is_ended_once_and_how_far_it_is_meanwhile_does_not_take_that_back() {
        let engine = EngineGeneration::new(1);
        let mut book = TaskBook::default();
        book.put(engine, seen(1, "connected"));
        assert_eq!(book.end_step("k/t1", Some(engine)), None, "nobody wants it ended");
        assert_eq!([(); 2].map(|()| book.end("k/t1")), [true, false], "that is known");
        let owner = seen(1, "connected").owner;
        assert_eq!(book.end_step("k/t1", Some(engine)), Some(EndStep::Tell { engine, owner }));
        assert!(book.put(engine, seen(2, "connected")));
        assert_eq!(book.of("ses_1")[0].end, TaskEnd::Wanted);
        assert_eq!(book.end_step("k/t1", Some(engine)), None, "the engine is asked once");
        book.end_answered("k/t1", true);
        let task = &book.of("ses_1")[0];
        assert_eq!((task.cancel_requested, task.end), (true, TaskEnd::Settled), "the connector says when it is over");
        assert!(!book.end("k/t1") && book.left_behind(None).is_empty());

        let mut over = view("t1", "ses_1", 3);
        over["status"] = json!("completed");
        book.put(engine, told(over));
        assert!(!book.end("k/t1") && !book.end("k/t9"));
    }

    /// The engine that is asked to end `k/t1` now, or `None` where another is to take it up first.
    fn step(book: &mut TaskBook, runs: Option<EngineGeneration>) -> Option<Option<EngineGeneration>> {
        book.end_step("k/t1", runs).map(|step| match step {
            EndStep::Tell { engine, .. } => Some(engine),
            EndStep::TakeUp { session } => {
                assert_eq!(session, "ses_1");
                None
            }
        })
    }

    /// The engine that has a task is lost: before the user wants it ended, while that one is asked, or while its connector
    /// is away. The wish stands, another engine takes the task up and is asked once.
    #[test]
    fn a_task_the_user_wants_ended_is_taken_up_by_the_next_engine_and_ended_there() {
        let (first, next) = (EngineGeneration::new(1), EngineGeneration::new(2));
        for lost in ["before", "asked", "away"] {
            let mut book = TaskBook::default();
            book.put(first, seen(7, if lost == "away" { "reconnecting" } else { "connected" }));
            assert!(book.end("k/t1"));
            if lost != "before" {
                assert_eq!(step(&mut book, Some(first)), Some(Some(first)), "{lost}");
                assert_eq!(step(&mut book, None), None, "{lost}: it is still asked");
                book.end_answered("k/t1", false);
                assert_eq!(step(&mut book, Some(first)), None, "{lost}: nobody knows yet that it is gone");
                assert!(book.left_behind(Some(first)).is_empty(), "{lost}");
            }
            assert_eq!(book.left_behind(None), ["k/t1"], "{lost}");
            assert_eq!([(); 2].map(|()| step(&mut book, None)), [Some(None), None], "{lost}: one engine is started");
            assert_eq!(step(&mut book, Some(next)), None, "{lost}: it runs and has not told of the task");
            assert!(!book.is_of("k/t1", next));
            book.put(next, seen(0, "connected"));
            assert!(book.is_of("k/t1", next) && book.left_behind(Some(next)).is_empty(), "{lost}");
            assert_eq!([(); 2].map(|()| step(&mut book, Some(next))), [Some(Some(next)), None], "{lost}");
            book.is_taken_up("k/t1", Some(next));
            book.end_answered("k/t1", true);
            let task = &book.of("ses_1")[0];
            assert_eq!((task.cancel_requested, task.end), (true, TaskEnd::Settled), "{lost}");
            assert_eq!(step(&mut book, None), None, "{lost}");
        }
    }

    /// The engine that takes a task up is lost before it says whether it has it. That is no answer: the next one ends it,
    /// whether that tells of the task before anybody noticed the loss or after. An engine that says it has no such task is
    /// one, unless a later one has it by then.
    #[test]
    fn the_wish_outlives_an_engine_that_is_lost_before_it_says_whether_it_has_the_task() {
        let [first, second, third] = [1, 2, 3].map(EngineGeneration::new);
        for (is_told_first, answered) in [(false, None), (true, None), (true, Some(second))] {
            let mut book = TaskBook::default();
            book.put(first, seen(7, "connected"));
            assert!(book.end("k/t1"));
            assert_eq!(step(&mut book, None), Some(None));
            if is_told_first {
                book.put(third, seen(0, "connected"));
            }
            book.is_taken_up("k/t1", answered);
            assert_eq!(book.of("ses_1")[0].end, TaskEnd::Wanted, "{is_told_first} {answered:?}");
            if !is_told_first {
                assert_eq!(step(&mut book, Some(third)), Some(None), "it is asked for the task as well");
                book.put(third, seen(0, "connected"));
                book.is_taken_up("k/t1", Some(third));
            }
            assert_eq!([(); 2].map(|()| step(&mut book, Some(third))), [Some(Some(third)), None], "{is_told_first}");
            book.end_answered("k/t1", true);
            assert_eq!(book.of("ses_1")[0].end, TaskEnd::Settled);
        }
    }

    /// Its engine is asked again as soon as the connector is back, and not before.
    #[test]
    fn a_task_whose_connector_is_away_is_ended_once_that_is_back() {
        let engine = EngineGeneration::new(1);
        let mut book = TaskBook::default();
        book.put(engine, seen(0, "connected"));
        book.end("k/t1");
        assert!(step(&mut book, Some(engine)).is_some());
        book.end_answered("k/t1", false);
        assert_eq!(book.of("ses_1")[0].end, TaskEnd::Wanted, "it says so before it has looked");
        for (revision, transport, is_due) in
            [(1, "reconnecting", false), (2, "reconnecting", false), (3, "connected", true), (4, "connected", false)]
        {
            book.put(engine, seen(revision, transport));
            assert_eq!(step(&mut book, Some(engine)).is_some(), is_due, "{revision} {transport}");
        }
        // It goes again while the engine is asked, and is back before that answers.
        book.put(engine, seen(5, "reconnecting"));
        book.put(engine, seen(6, "connected"));
        assert_eq!(step(&mut book, Some(engine)), None, "the engine is still asked");
        book.end_answered("k/t1", false);
        assert!(step(&mut book, Some(engine)).is_some());
    }

    #[test]
    fn a_task_that_cannot_be_ended_says_so_and_can_be_ended_again() {
        let engine = EngineGeneration::new(1);
        let mut book = TaskBook::default();
        book.put(engine, seen(0, "connected"));
        let end = |book: &TaskBook| book.of("ses_1")[0].end;
        book.end("k/t1");
        for turn in 0..MOST_TRIES {
            assert_eq!(end(&book), TaskEnd::Wanted, "{turn}");
            assert!(step(&mut book, Some(engine)).is_some(), "{turn}");
            book.put(engine, seen(u64::from(2 * turn + 1), "reconnecting"));
            book.end_answered("k/t1", false);
            book.put(engine, seen(u64::from(2 * turn + 2), "connected"));
        }
        // It does not take it, and is asked all the same each time it is back.
        assert_eq!((end(&book), step(&mut book, Some(engine))), (TaskEnd::Failed, Some(Some(engine))));
        book.end_answered("k/t1", false);
        assert_eq!((end(&book), step(&mut book, Some(engine))), (TaskEnd::Failed, None));
        assert!(book.end("k/t1") && end(&book) == TaskEnd::Wanted);
        assert_eq!(step(&mut book, None), Some(None));
        book.is_taken_up("k/t1", None);
        for _ in 0..2 {
            assert!(step(&mut book, Some(engine)).is_some(), "it is due until somebody could go and ask");
            book.end_failed("k/t1");
            assert_eq!(end(&book), TaskEnd::Failed);
        }
        assert!(book.end("k/t1") && step(&mut book, Some(engine)).is_some());
        book.end_failed("k/t9");
        assert!(book.of("ses_9").is_empty());
    }

    /// The connector has the task and does not end it now. The engine tells of that beside its answer, and either may come
    /// first. The task goes on and can be ended like before. Nobody asks on without the user, also where the connector was
    /// away meanwhile.
    #[test]
    fn a_connector_that_has_the_task_and_refuses_to_end_it_is_asked_again_only_for_the_user() {
        let engine = EngineGeneration::new(1);
        let after = |refusals: u64, revision: u64, transport: &str| {
            let mut task = view("t1", "ses_1", revision);
            (task["transport"], task["cancelRefusals"]) = (json!(transport), json!(refusals));
            told(task)
        };
        let now = |book: &TaskBook| {
            let task = book.of("ses_1").remove(0);
            (task.status, task.cancel_requested, task.end)
        };
        for is_told_first in [true, false] {
            let mut book = TaskBook::default();
            book.put(engine, seen(0, "connected"));
            for press in 1..=2 {
                let what = format!("{is_told_first} {press}");
                assert!(book.end("k/t1") && step(&mut book, Some(engine)).is_some(), "{what}");
                book.put(engine, after(press - 1, 10 * press, "connected"));
                assert_eq!(now(&book), (TaskStatus::Working, false, TaskEnd::Wanted), "{what}: it was refused before");
                let refused = after(press, 10 * press + 1, "connected");
                if is_told_first {
                    book.put(engine, refused);
                    book.end_answered("k/t1", false);
                } else {
                    book.end_answered("k/t1", false);
                    book.put(engine, refused);
                }
                for (revision, transport) in [(2, "reconnecting"), (3, "connected")] {
                    assert_eq!(now(&book), (TaskStatus::Working, false, TaskEnd::Failed), "{what}");
                    assert_eq!(step(&mut book, Some(engine)), None, "{what}");
                    book.put(engine, after(press, 10 * press + revision, transport));
                }
                assert_eq!(step(&mut book, Some(engine)), None, "{what}");
                let asks = after(press, 10 * press + 4, "connected");
                book.put(engine, ConnectorTask { status: TaskStatus::InputRequired, ..asks });
                assert_eq!(now(&book), (TaskStatus::InputRequired, false, TaskEnd::Settled), "{what}: it goes on");
            }
            // It ends while the engine is asked once more.
            assert!(book.end("k/t1") && step(&mut book, Some(engine)).is_some(), "{is_told_first}");
            book.put(engine, ConnectorTask { status: TaskStatus::Completed, ..after(2, 40, "connected") });
            book.end_answered("k/t1", is_told_first);
            assert_eq!(now(&book), (TaskStatus::Completed, false, TaskEnd::Settled), "{is_told_first}");
        }
    }

    /// The program that ran it is gone, and with it all that anybody knew of it. The connector says so where the engine still
    /// follows the task, and the engine itself where it does not have it either. There is nothing left to end then, and no
    /// engine is started for it any more. One that tells of it after all is right.
    #[test]
    fn a_task_nobody_has_any_more_is_over_and_what_the_user_wanted_with_it() {
        let [first, next] = [1, 2].map(EngineGeneration::new);
        let now = |book: &TaskBook| {
            let task = book.of("ses_1").remove(0);
            (task.status, task.is_lost, task.end)
        };
        for says in ["the connector", "the engine"] {
            let mut book = TaskBook::default();
            book.put(first, seen(7, "connected"));
            assert!(book.end("k/t1"));
            assert_eq!(step(&mut book, None), Some(None), "{says}");
            if says == "the connector" {
                let mut lost = view("t1", "ses_1", 1);
                (lost["status"], lost["statusMessage"], lost["lost"]) =
                    (json!("failed"), json!("no such task"), json!(true));
                assert!(book.put(next, told(lost)));
            }
            book.is_taken_up("k/t1", Some(next));
            assert_eq!(now(&book), (TaskStatus::Failed, true, TaskEnd::Settled), "{says}");
            assert_eq!([Some(next), None].map(|runs| step(&mut book, runs)), [None, None], "{says}");
            assert!(book.left_behind(None).is_empty() && !book.end("k/t1"), "{says}");
        }

        let mut book = TaskBook::default();
        book.put(first, seen(7, "connected"));
        assert!(book.end("k/t1") && step(&mut book, None).is_some());
        book.is_taken_up("k/t1", Some(next));
        assert!(book.put(next, seen(0, "connected")));
        assert_eq!(now(&book), (TaskStatus::Working, false, TaskEnd::Settled));
        assert!(book.end("k/t1"), "it can be ended like any other");
    }

    /// Every engine that is started for it is lost before it says which tasks it has. The user hears that it does not work,
    /// and none is started for it forever. What they want stands: the next engine that runs, for whatever, has the
    /// connector told, whether it tells of the task by itself or is asked for it, which each is once.
    #[test]
    fn the_wish_outlives_all_the_engines_that_are_lost_for_it() {
        let end = |book: &TaskBook| book.of("ses_1")[0].end;
        for is_asked_for in [false, true] {
            let mut book = TaskBook::default();
            book.put(EngineGeneration::new(1), seen(7, "connected"));
            assert!(book.end("k/t1"));
            for turn in 0..MOST_TRIES {
                assert_eq!((end(&book), step(&mut book, None)), (TaskEnd::Wanted, Some(None)), "{turn}");
                book.is_taken_up("k/t1", None);
            }
            assert_eq!((end(&book), step(&mut book, None)), (TaskEnd::Failed, None), "{is_asked_for}");
            assert_eq!(book.left_behind(None), ["k/t1"]);

            let [silent, lost, next] = [7, 8, 9].map(EngineGeneration::new);
            if is_asked_for {
                assert_eq!([(); 2].map(|()| step(&mut book, Some(silent))), [Some(None), None]);
                book.is_taken_up("k/t1", None);
                assert_eq!(step(&mut book, Some(silent)), None, "it said nothing, and is not asked on and on");
                // The next one runs before anybody knows that the one that was asked is lost.
                assert_eq!([lost, next].map(|runs| step(&mut book, Some(runs))), [Some(None), None]);
                book.is_taken_up("k/t1", None);
                assert_eq!(step(&mut book, Some(next)), Some(None));
            }
            book.put(next, seen(0, "reconnecting"));
            assert_eq!(step(&mut book, Some(next)), Some(Some(next)), "{is_asked_for}");
            book.end_answered("k/t1", false);
            assert_eq!(step(&mut book, Some(next)), None, "{is_asked_for}: its connector is not there yet");
            book.put(next, seen(1, "connected"));
            assert_eq!([(); 2].map(|()| step(&mut book, Some(next))), [Some(Some(next)), None], "{is_asked_for}");
            book.end_answered("k/t1", true);
            let task = &book.of("ses_1")[0];
            assert_eq!((task.cancel_requested, task.end), (true, TaskEnd::Settled), "{is_asked_for}");
            assert!(book.left_behind(None).is_empty());
        }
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
