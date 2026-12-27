//! What the work of an engine goes back to: the step of the user's chat that began it.
//!
//! The engine keeps with every step which agent it worked with, and with every call which subagent it sent out. Both
//! stay as they were when the chat is given another agent, and so does the tier they stand for.

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId};
use codepuppy_permissions::network_activity::{RunningWork, WorkKind};
use codepuppy_permissions::unfence::WorkOrigin;
use serde_json::Value;

use super::EngineConnectionHandle;
use super::history::{EngineReadError, find_message, read, read_info};
use crate::client::EngineRequest;
use crate::session_shapes::text;

/// How something began in one session.
struct Began {
    /// By the engine's clock, in milliseconds.
    at: u64,
    agent: String,
    by_step: bool,
}

impl Began {
    fn step(message: &Value) -> Option<Self> {
        let agent = text(message, "agent").filter(|_| text(message, "type") == Some("assistant"))?;
        Some(Self { at: created(message)?, agent: agent.to_owned(), by_step: true })
    }
}

fn created(entry: &Value) -> Option<u64> {
    entry.pointer("/time/created")?.as_u64()
}

/// The calls of a step.
fn calls(message: &Value) -> impl Iterator<Item = &Value> {
    let parts = message.get("content").and_then(Value::as_array).into_iter().flatten();
    parts.filter(|part| text(part, "type") == Some("tool"))
}

/// Whether the step sent out the subagent `child`, or had it go on.
fn sent_out(message: &Value, child: &str) -> bool {
    let of = |call: &Value| call.pointer("/state/metadata/sessionID").and_then(Value::as_str) == Some(child);
    calls(message).any(|call| text(call, "name") == Some("subagent") && of(call))
}

impl EngineConnectionHandle {
    /// The host directory `session` belongs to, as the engine's session record reports it.
    pub fn session_directory(&self, session: &SessionId) -> Option<CanonicalDirectory> {
        let info = read_info(self, session).ok()?;
        let folder = info.get("location").and_then(|location| text(location, "directory"))?;
        self.directories().to_host(folder).ok()
    }

    /// What `work` goes back to; `None` unless the engine names all of it. `at_work` is what ran when it began. Waits
    /// for the engine.
    pub fn origin_of(&self, work: &RunningWork, at_work: &[RunningWork]) -> Option<WorkOrigin> {
        match &work.kind {
            WorkKind::Tool { message, .. } => {
                self.origin_of_call(&work.session.session, work.session.directory.as_str(), message)
            }
            WorkKind::Shell(shell) => self.origin_of_shell(work, shell, at_work).ok()?,
        }
    }

    /// The same for a call that the step `message` of `session` makes now. A step that is over makes none: whoever
    /// asks for one comes too late.
    pub fn origin_of_call(&self, session: &SessionId, directory: &str, message: &MessageId) -> Option<WorkOrigin> {
        let path = ["api", "session", session.as_str(), "message", message.as_str()];
        let answer = read(self, &EngineRequest::get(&path)).ok()?;
        let is_it = |step: &&Value| text(step, "id") == Some(message.as_str());
        let step = answer.get("data").filter(is_it)?;
        let is_over = step.pointer("/time/completed").is_some_and(|at| !at.is_null());
        self.traced(session, directory, Began::step(step).filter(|_| !is_over)?)
    }

    /// Follows what `began` in `session` up to the chat it is done for.
    fn traced(&self, session: &SessionId, directory: &str, mut began: Began) -> Option<WorkOrigin> {
        let sessions = self.sessions_up(session, directory)?;
        let mut is_driven = began.by_step;
        for pair in sessions.windows(2) {
            let [(_, child), (parent, chat)] = pair else { return None };
            began = self.called(parent, chat, child, began.at).ok()?;
            is_driven &= began.by_step;
        }
        let prompt = sessions.last().and_then(|(root, _)| {
            find_message(self, root, "user", |msg| {
                (created(msg)? <= began.at).then(|| MessageId::new(text(msg, "id")?).ok())?
            })
            .ok()
            .flatten()
        });
        let lineage = sessions.into_iter().map(|(session, _)| session).collect();
        Some(WorkOrigin { lineage, agent: began.agent, is_driven, prompt })
    }

    /// How the subagent `child` came to do what it does since `at`: the last step of `parent` until then that sent it
    /// out or had it go on. Without one a command made it, which leaves no call.
    fn called(&self, parent: &SessionId, chat: &Value, child: &Value, at: u64) -> Result<Began, EngineReadError> {
        let (id, made) = text(child, "id").zip(created(child)).ok_or(EngineReadError::Malformed)?;
        let found = find_message(self, parent, "assistant", |step| {
            let began = created(step).filter(|began| *began <= at)?;
            // The one that made it is the last from before it was there.
            if sent_out(step, id) { Some(Began::step(step)) } else { (began <= made).then_some(None) }
        })?;
        found.flatten().map_or_else(|| self.went_by(parent, chat, made), Ok)
    }

    /// What `chat` went by at the time `at`, when something began in it that no step called.
    fn went_by(&self, session: &SessionId, chat: &Value, at: u64) -> Result<Began, EngineReadError> {
        let mut agent = text(chat, "agent").map(str::to_owned);
        find_message(self, session, "agent-switched", |switched| {
            let is_later = created(switched).is_none_or(|switched| switched > at);
            agent = text(switched, if is_later { "previous" } else { "agent" }).map(str::to_owned);
            (!is_later).then_some(())
        })?;
        Ok(Began { at, agent: agent.ok_or(EngineReadError::Malformed)?, by_step: false })
    }

    /// The same for `shell`: a call started it, or the user themselves. Models give later calls the same name again.
    /// The call that started it still runs when it begins; without one its step is known if no other has that name.
    fn origin_of_shell(
        &self,
        work: &RunningWork,
        shell: &str,
        at_work: &[RunningWork],
    ) -> Result<Option<WorkOrigin>, EngineReadError> {
        let (session, directory) = (&work.session.session, work.session.directory.as_str());
        let request = EngineRequest::get(&["api", "shell", shell]).query("location[directory]", directory);
        let answer = read(self, &request)?;
        let info = answer.get("data").ok_or(EngineReadError::Malformed)?;
        let of = |member: &str| info.get("metadata").and_then(|metadata| text(metadata, member));
        if of("sessionID") != Some(session.as_str()) {
            return Ok(None);
        }
        let began = if let Some(name) = of("callID") {
            let is_named = |other: &WorkKind| matches!(other, WorkKind::Tool { call, .. } if call == name);
            let mut now = at_work.iter().filter(|other| other.session == work.session && is_named(&other.kind));
            if let Some(call) = now.next() {
                return Ok(call.origin.clone().filter(|_| now.next().is_none()));
            }
            let mut steps = Vec::new();
            find_message(self, session, "assistant", |step| {
                steps.extend(calls(step).any(|own| text(own, "id") == Some(name)).then(|| Began::step(step)));
                (steps.len() > 1).then_some(())
            })?;
            steps.pop().filter(|_| steps.is_empty()).flatten()
        } else {
            let at = info.pointer("/time/started").and_then(Value::as_u64).ok_or(EngineReadError::Malformed)?;
            let chat = read(self, &EngineRequest::get(&["api", "session", session.as_str()]))?;
            Some(self.went_by(session, chat.get("data").ok_or(EngineReadError::Malformed)?, at)?)
        };
        Ok(began.and_then(|began| self.traced(session, directory, began)))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::CanonicalDirectory;
    use codepuppy_permissions::egress_documents::EgressSessionRef;
    use serde_json::json;

    use super::*;
    use crate::connection::EngineConnections;
    use crate::connection::tests::external;
    use crate::test_support::{LoopbackServer, Reply, error};

    const FOLDER: &str = "/work/repo";

    /// A step of a chat at `at`, with the subagents it sent out, and the shell its call started.
    fn step(id: &str, at: u64, agent: &str, sent_out: &[&str]) -> Value {
        let call = |child: &&str| {
            json!({ "type": "tool", "id": format!("call_{child}"), "name": "subagent",
                "state": { "status": "completed", "input": {}, "metadata": { "sessionID": child, "status": "running" } } })
        };
        let mut content: Vec<Value> = sent_out.iter().map(call).collect();
        content.push(json!({ "type": "tool", "id": format!("call_of_{id}"), "name": "shell",
            "state": { "status": "running", "input": {}, "metadata": { "sessionID": "ses_new" } } }));
        json!({ "id": id, "type": "assistant", "agent": agent, "time": { "created": at }, "content": content })
    }

    fn switched(at: u64, from: &str, to: &str) -> Value {
        json!({ "id": format!("msg_s{at}"), "type": "agent-switched", "agent": to, "previous": from,
            "time": { "created": at } })
    }

    fn user_prompt(id: &str, at: u64) -> Value {
        json!({ "id": id, "type": "user", "time": { "created": at }, "content": [] })
    }

    /// The messages of each session, oldest first. The chat asked until 25, was outside the fence until 45 and works
    /// by itself since; `ses_old` was sent out by the step that asked and went on for the one at 40, `ses_new` was
    /// sent out by that one, and `ses_command` was made by a command while the chat was outside.
    fn messages(session: &str) -> Vec<Value> {
        let mut over = step("msg_over", 5, "codepuppy-ask", &[]);
        over["time"]["completed"] = json!(9);
        match session {
            "ses_chat" => vec![
                user_prompt("msg_u0", 4),
                over,
                user_prompt("msg_u1", 9),
                step("msg_ask", 10, "codepuppy-ask", &["ses_old"]),
                switched(25, "codepuppy-ask", "codepuppy-unsandboxed"),
                user_prompt("msg_u2", 38),
                step("msg_out", 40, "codepuppy-unsandboxed", &["ses_new", "ses_old"]),
                switched(45, "codepuppy-unsandboxed", "build"),
                user_prompt("msg_u3", 48),
                step("msg_auto", 50, "build", &[]),
            ],
            "ses_old" => vec![step("msg_left", 20, "general", &[]), step("msg_on", 42, "general", &[])],
            "ses_new" => vec![step("msg_new", 43, "general", &["ses_deep"])],
            "ses_deep" => vec![step("msg_deep", 60, "general", &[])],
            "ses_command" => vec![step("msg_command", 32, "reviewer", &[])],
            "ses_quiet" => vec![step("msg_quiet", 12, "build", &[])],
            // Both steps gave their call the same name.
            "ses_again" => [("msg_first", 10, "codepuppy-ask"), ("msg_second", 50, "build")]
                .map(|(id, at, agent)| {
                    let mut step = step(id, at, agent, &[]);
                    step["content"][0]["id"] = json!("call_1");
                    step
                })
                .to_vec(),
            _ => Vec::new(),
        }
    }

    fn info(session: &str) -> Option<Value> {
        let (parent, made, agent) = match session {
            "ses_chat" | "ses_quiet" | "ses_again" => (Value::Null, 1, "build"),
            "ses_old" => (json!("ses_chat"), 12, "general"),
            "ses_new" => (json!("ses_chat"), 41, "general"),
            "ses_deep" => (json!("ses_new"), 44, "general"),
            "ses_command" => (json!("ses_chat"), 30, "reviewer"),
            _ => return None,
        };
        Some(json!({ "id": session, "parentID": parent, "agent": agent, "time": { "created": made },
            "location": { "directory": FOLDER } }))
    }

    /// Two messages to a page, so that every search has to turn some.
    fn page(session: &str, query: &str) -> Reply {
        let asked = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='));
        let kind = asked("type").unwrap();
        let mut found = messages(session);
        found.retain(|message| message["type"] == kind);
        found.reverse();
        let from: usize = asked("cursor").map_or(0, |cursor| cursor.parse().unwrap());
        let next = (from + 2 < found.len()).then(|| (from + 2).to_string());
        let data: Vec<_> = found.into_iter().skip(from).take(2).collect();
        Reply::Json(200, json!({ "data": data, "cursor": { "next": next } }))
    }

    fn engine() -> LoopbackServer {
        LoopbackServer::start(|request| {
            let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
            let parts: Vec<&str> = path.split('/').skip(2).collect();
            let data = |found: Option<Value>| match found {
                Some(found) => Reply::Json(200, json!({ "data": found })),
                None => error(404, "SessionNotFoundError"),
            };
            match *parts.as_slice() {
                ["session", session] => data(info(session)),
                ["session", session, "message"] => page(session, query),
                ["session", session, "message", id] => {
                    data(messages(session).into_iter().find(|message| message["id"] == id))
                }
                ["shell", shell] => {
                    let metadata = match shell {
                        "sh_ask" => Some(json!({ "sessionID": "ses_chat", "callID": "call_of_msg_ask" })),
                        "sh_deep" => Some(json!({ "sessionID": "ses_deep", "callID": "call_of_msg_deep" })),
                        "sh_user" => Some(json!({ "sessionID": "ses_chat" })),
                        "sh_lost" => Some(json!({ "sessionID": "ses_chat", "callID": "call_of_nobody" })),
                        "sh_again" => Some(json!({ "sessionID": "ses_again", "callID": "call_1" })),
                        _ => None,
                    };
                    data(metadata.map(|metadata| json!({ "metadata": metadata, "time": { "started": 30 } })))
                }
                _ => error(404, "NotFound"),
            }
        })
    }

    /// `steps`, `sameRoot`, `driven`, `staleChild` and `subcommand` of the permission acceptance.
    #[test]
    fn every_call_goes_back_to_the_step_of_the_chat_that_began_it() {
        let server = engine();
        let connections = EngineConnections::new();
        let engine = connections.open(external(&server, 1)).unwrap();
        let at = |session: &str, message: &str| {
            let (session, message) = (SessionId::new(session).unwrap(), MessageId::new(message).unwrap());
            let origin = engine.origin_of_call(&session, FOLDER, &message)?;
            Some((origin.agent, origin.lineage.len(), origin.is_driven))
        };
        let by = |agent: &str, depth: usize, is_driven: bool| Some((agent.to_owned(), depth, is_driven));
        for (session, message, origin) in [
            ("ses_chat", "msg_ask", by("codepuppy-ask", 1, true)),
            ("ses_chat", "msg_out", by("codepuppy-unsandboxed", 1, true)),
            ("ses_chat", "msg_auto", by("build", 1, true)),
            // The one the asking step left behind does its own work until the later step has it go on.
            ("ses_old", "msg_left", by("codepuppy-ask", 2, true)),
            ("ses_old", "msg_on", by("codepuppy-unsandboxed", 2, true)),
            ("ses_new", "msg_new", by("codepuppy-unsandboxed", 2, true)),
            ("ses_deep", "msg_deep", by("codepuppy-unsandboxed", 3, true)),
            // A command leaves no call. It counts what the chat went by then, and nobody drives it.
            ("ses_command", "msg_command", by("codepuppy-unsandboxed", 2, false)),
            ("ses_quiet", "msg_quiet", by("build", 1, true)),
            ("ses_chat", "msg_over", None),
            ("ses_chat", "msg_unknown", None),
            ("ses_chat", "msg_new", None),
            ("ses_unknown", "msg_new", None),
        ] {
            assert_eq!(at(session, message), origin, "{session} {message}");
        }
        let elsewhere = SessionId::new("ses_chat").unwrap();
        assert_eq!(engine.origin_of_call(&elsewhere, "/work/other", &MessageId::new("msg_ask").unwrap()), None);
        assert_eq!(engine.session_directory(&elsewhere), Some(CanonicalDirectory::new(FOLDER).unwrap()));
        // Both parent step and its subagent inherit the initiating user prompt ID even after `msg_u3` arrives at 48.
        let prompt_of = |session: &str, message: &str| {
            engine
                .origin_of_call(&SessionId::new(session).unwrap(), FOLDER, &MessageId::new(message).unwrap())
                .and_then(|o| o.prompt)
                .map(|p| p.as_str().to_owned())
        };
        assert_eq!(prompt_of("ses_chat", "msg_ask").as_deref(), Some("msg_u1"));
        assert_eq!(prompt_of("ses_old", "msg_left").as_deref(), Some("msg_u1"));
        assert_eq!(prompt_of("ses_old", "msg_on").as_deref(), Some("msg_u2"));
        assert_eq!(prompt_of("ses_deep", "msg_deep").as_deref(), Some("msg_u2"));
        assert_eq!(prompt_of("ses_chat", "msg_auto").as_deref(), Some("msg_u3"));
    }

    #[test]
    fn a_shell_goes_back_to_the_call_that_started_it_or_to_what_the_chat_went_by_then() {
        let server = engine();
        let connections = EngineConnections::new();
        let engine = connections.open(external(&server, 1)).unwrap();
        let work = |session: &str, kind: WorkKind| {
            let directory = CanonicalDirectory::new(FOLDER).unwrap();
            let session = EgressSessionRef { generation: 1, session: SessionId::new(session).unwrap(), directory };
            RunningWork::new(kind, session)
        };
        let begins = |session: &str, shell: &str, at_work: &[RunningWork]| {
            let origin = engine.origin_of(&work(session, WorkKind::Shell(shell.to_owned())), at_work)?;
            Some((origin.agent, origin.is_driven))
        };
        let runs = |session: &str, shell: &str| begins(session, shell, &[]);
        let by = |agent: &str, is_driven: bool| Some((agent.to_owned(), is_driven));
        assert_eq!(runs("ses_chat", "sh_ask"), by("codepuppy-ask", true), "its call is over long ago");
        assert_eq!(runs("ses_deep", "sh_deep"), by("codepuppy-unsandboxed", true));
        assert_eq!(runs("ses_chat", "sh_user"), by("codepuppy-unsandboxed", false), "the user started it themselves");
        for (session, shell) in [("ses_chat", "sh_deep"), ("ses_chat", "sh_lost"), ("ses_chat", "sh_unknown")] {
            assert_eq!(runs(session, shell), None, "{shell}");
        }
        assert_eq!(runs("ses_again", "sh_again"), None, "two steps made a call of that name");
        let call = |session: &str, message: &str| {
            let message = MessageId::new(message).unwrap();
            let call = "call_1".to_owned();
            let call =
                work(session, WorkKind::Tool { invocation: "1".to_owned(), message, call, tool: "shell".to_owned() });
            RunningWork { origin: engine.origin_of(&call, &[]), ..call }
        };
        for (at_work, origin) in [
            (call("ses_again", "msg_first"), by("codepuppy-ask", true)),
            (call("ses_again", "msg_second"), by("build", true)),
            (call("ses_again", "msg_unknown"), None),
            (call("ses_chat", "msg_second"), None),
        ] {
            assert_eq!(begins("ses_again", "sh_again", std::slice::from_ref(&at_work)), origin, "{at_work:?}");
        }
        drop(server);
        assert_eq!(runs("ses_chat", "sh_ask"), None, "an engine that is gone says nothing");
    }
}
