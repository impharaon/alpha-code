//! What the work of an engine goes back to: the step of the user's chat that began it.
//!
//! The engine keeps with every step which agent it worked with, and with every call which subagent it sent out. Both
//! stay as they were when the chat is given another agent, and so does the tier they stand for.

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId};
use codepuppy_contracts::permissions::{ASK_AGENT, AUTO_AGENT, PermissionTier, READONLY_AGENT, UNSANDBOXED_AGENT};
use codepuppy_permissions::network_activity::{RunningWork, WorkKind};
use codepuppy_permissions::unfence::WorkOrigin;
use serde_json::Value;

use super::EngineConnectionHandle;
use super::history::{EngineReadError, read, read_all_messages, read_info};
use crate::client::EngineRequest;
use crate::session_shapes::text;

/// How something began in one session, located by its place in that session's ordered message stream.
struct Began {
    messages: Vec<Value>,
    place: Option<usize>,
    agent: String,
    by_step: bool,
    unplaced_prompt: Option<MessageId>,
}

const fn tier_rank(tier: PermissionTier) -> u8 {
    match tier {
        PermissionTier::ReadOnly => 0,
        PermissionTier::Ask => 1,
        PermissionTier::Auto => 2,
        PermissionTier::FullUnsandboxed => 3,
    }
}

const fn canonical_agent(tier: PermissionTier) -> &'static str {
    match tier {
        PermissionTier::ReadOnly => READONLY_AGENT,
        PermissionTier::Ask => ASK_AGENT,
        PermissionTier::Auto => AUTO_AGENT,
        PermissionTier::FullUnsandboxed => UNSANDBOXED_AGENT,
    }
}

/// Where two tier-bearing agents disagree, keep the stricter one; when `agent` carries no tier of its own, a
/// restrictive `other` (`ReadOnly` or `Ask`) clamps it without ever granting `UNSANDBOXED_AGENT`.
fn clamp_agent(agent: String, other: Option<&str>) -> String {
    let Some(other) = other else { return agent };
    let Some(other_tier) = PermissionTier::named_by_agent(other) else { return agent };
    match PermissionTier::named_by_agent(&agent) {
        Some(own_tier) if tier_rank(other_tier) < tier_rank(own_tier) => other.to_owned(),
        None if matches!(other_tier, PermissionTier::ReadOnly | PermissionTier::Ask) => other.to_owned(),
        _ => agent,
    }
}

/// Strictest agent across candidates when the exact place among switches cannot be told: any agent that carries no
/// tier of its own counts no wider than `Ask`.
fn strictest_of<'a>(agents: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut iter = agents.into_iter();
    let first = iter.next()?;
    let mut all_same = true;
    let rank_of = |name: &str| PermissionTier::named_by_agent(name).unwrap_or(PermissionTier::Ask);
    let mut strictest = rank_of(first);
    for next in iter {
        if next != first {
            all_same = false;
        }
        let tier = rank_of(next);
        if tier_rank(tier) < tier_rank(strictest) {
            strictest = tier;
        }
    }
    Some(if all_same { first.to_owned() } else { canonical_agent(strictest).to_owned() })
}

/// The calls of a step.
fn calls(message: &Value) -> impl Iterator<Item = &Value> {
    let parts = message.get("content").and_then(Value::as_array).into_iter().flatten();
    parts.filter(|part| text(part, "type") == Some("tool"))
}

/// What `chat` went by at `place` in its ordered `messages` (oldest first). Without a known place, keeps the single
/// agent if `chat` never switched, or the strictest tier across all agents `chat` went by.
fn went_by(messages: &[Value], chat: &Value, place: Option<usize>) -> Option<String> {
    if let Some(idx) = place {
        let entry = messages.get(idx)?;
        if matches!(text(entry, "type"), Some("assistant" | "agent-switched"))
            && let Some(agent) = text(entry, "agent")
        {
            return Some(agent.to_owned());
        }
        if let Some(switched) = messages[..=idx].iter().rfind(|msg| text(msg, "type") == Some("agent-switched")) {
            return text(switched, "agent").map(str::to_owned);
        }
        if let Some((offset, switched)) =
            messages[idx + 1..].iter().enumerate().find(|(_, msg)| text(msg, "type") == Some("agent-switched"))
        {
            if let Some(previous) = text(switched, "previous") {
                return Some(previous.to_owned());
            }
            let before = messages[..idx + 1 + offset]
                .iter()
                .filter(|msg| text(msg, "type") == Some("assistant"))
                .filter_map(|msg| text(msg, "agent"));
            return strictest_of(before);
        }
        let turn_start = messages[..=idx].iter().rposition(|msg| text(msg, "type") == Some("user")).unwrap_or(0);
        let turn_end = messages[idx + 1..]
            .iter()
            .position(|msg| text(msg, "type") == Some("user"))
            .map_or(messages.len(), |offset| idx + 1 + offset);
        let in_turn = messages[turn_start..turn_end]
            .iter()
            .filter(|msg| text(msg, "type") == Some("assistant"))
            .filter_map(|msg| text(msg, "agent"));
        if let Some(agent) = strictest_of(in_turn) {
            return Some(agent);
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    let mut saw_known_before_switch = false;
    for msg in messages {
        match text(msg, "type") {
            Some("assistant") => {
                if let Some(agent) = text(msg, "agent") {
                    seen.push(agent);
                    saw_known_before_switch = true;
                }
            }
            Some("agent-switched") => {
                if let Some(previous) = text(msg, "previous") {
                    seen.push(previous);
                } else if !saw_known_before_switch {
                    seen.push(ASK_AGENT);
                }
                if let Some(agent) = text(msg, "agent") {
                    seen.push(agent);
                    saw_known_before_switch = true;
                }
            }
            _ => {}
        }
    }
    if let Some(current) = text(chat, "agent") {
        seen.push(current);
    }
    strictest_of(seen)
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
        if is_over || text(step, "type") != Some("assistant") {
            return None;
        }
        let agent = text(step, "agent")?.to_owned();
        let messages = read_all_messages(self, session).ok()?;
        let place = messages.iter().position(|entry| text(entry, "id") == Some(message.as_str()))?;
        let began = Began { messages, place: Some(place), agent, by_step: true, unplaced_prompt: None };
        self.traced(session, directory, began)
    }

    /// Follows what `began` in `session` up to the chat it is done for, by message sequence and linking ids alone.
    fn traced(&self, session: &SessionId, directory: &str, mut began: Began) -> Option<WorkOrigin> {
        let sessions = self.sessions_up(session, directory).ok()??;
        let mut is_driven = began.by_step;
        for pair in sessions.windows(2) {
            let [(child_id, _), (parent, chat)] = pair else { return None };
            began = self.called(parent, chat, child_id, began).ok()??;
            is_driven &= began.by_step;
        }
        let (_, root_info) = sessions.last()?;
        let (prompt, prompt_agent) = if let Some(idx) = began.place {
            let prompt_idx =
                began.messages[..=idx].iter().rposition(|msg| text(msg, "type") == Some("user")).filter(|&at| {
                    is_driven
                        || !began.messages[at + 1..=idx].iter().any(|msg| text(msg, "type") == Some("agent-switched"))
                });
            let prompt = prompt_idx.and_then(|at| MessageId::new(text(&began.messages[at], "id")?).ok());
            let at_prompt = prompt_idx
                .and_then(|at| went_by(&began.messages, root_info, Some(at)))
                .or_else(|| went_by(&began.messages, root_info, Some(idx)));
            (prompt, at_prompt)
        } else {
            (began.unplaced_prompt, went_by(&began.messages, root_info, None))
        };
        let agent = clamp_agent(began.agent, prompt_agent.as_deref());
        let lineage = sessions.into_iter().map(|(session, _)| session).collect();
        Some(WorkOrigin { lineage, agent, is_driven, prompt })
    }

    /// How the subagent `child_id` came to run at `child.place`: matches the child's turn ordinal in its ordered
    /// message stream to the corresponding `subagent` tool call naming `child_id` in `parent`. Without one, a command
    /// created the child and left no call in `parent`.
    fn called(
        &self,
        parent: &SessionId,
        chat: &Value,
        child_id: &SessionId,
        child: Began,
    ) -> Result<Option<Began>, EngineReadError> {
        let parent_messages = read_all_messages(self, parent)?;
        let mut parent_calls: Vec<(usize, String)> = Vec::new();
        for (idx, msg) in parent_messages.iter().enumerate() {
            if text(msg, "type") != Some("assistant") {
                continue;
            }
            let Some(step_agent) = text(msg, "agent") else { continue };
            let matches_child = |call: &&Value| {
                text(call, "name") == Some("subagent")
                    && call.pointer("/state/metadata/sessionID").and_then(Value::as_str) == Some(child_id.as_str())
            };
            let count = calls(msg).filter(matches_child).count();
            for _ in 0..count {
                parent_calls.push((idx, step_agent.to_owned()));
            }
        }
        if !parent_calls.is_empty() {
            if let Some(c_idx) = child.place {
                let has_user_prompts = child.messages.iter().any(|msg| text(msg, "type") == Some("user"));
                let (p_idx, p_agent) = if has_user_prompts {
                    let turn = child.messages[..=c_idx].iter().filter(|msg| text(msg, "type") == Some("user")).count();
                    if turn == 0 || turn > parent_calls.len() {
                        return Ok(None);
                    }
                    &parent_calls[turn - 1]
                } else if parent_calls.len() == 1 {
                    &parent_calls[0]
                } else {
                    let step_num =
                        child.messages[..=c_idx].iter().filter(|msg| text(msg, "type") == Some("assistant")).count();
                    if step_num == 0 || step_num > parent_calls.len() {
                        return Ok(None);
                    }
                    &parent_calls[step_num - 1]
                };
                let agent = clamp_agent(p_agent.clone(), Some(&child.agent));
                return Ok(Some(Began {
                    messages: parent_messages,
                    place: Some(*p_idx),
                    agent,
                    by_step: true,
                    unplaced_prompt: None,
                }));
            }
            if let [(p_idx, p_agent)] = parent_calls.as_slice() {
                let agent = clamp_agent(p_agent.clone(), Some(&child.agent));
                return Ok(Some(Began {
                    messages: parent_messages,
                    place: Some(*p_idx),
                    agent,
                    by_step: false,
                    unplaced_prompt: child.unplaced_prompt,
                }));
            }
            let Some(p_agent) = strictest_of(parent_calls.iter().map(|(_, agent)| agent.as_str())) else {
                return Ok(None);
            };
            let agent = clamp_agent(p_agent, Some(&child.agent));
            return Ok(Some(Began {
                messages: parent_messages,
                place: None,
                agent,
                by_step: false,
                unplaced_prompt: None,
            }));
        }
        let child_prompt = child.unplaced_prompt.or_else(|| {
            let c_idx = child.place?;
            let at = child.messages[..=c_idx].iter().rposition(|msg| text(msg, "type") == Some("user"))?;
            MessageId::new(text(&child.messages[at], "id")?).ok()
        });
        let Some(p_agent) = went_by(&parent_messages, chat, None) else { return Ok(None) };
        let agent = clamp_agent(p_agent, Some(&child.agent));
        Ok(Some(Began { messages: parent_messages, place: None, agent, by_step: false, unplaced_prompt: child_prompt }))
    }

    /// The same for `shell`: a call started it, or the user themselves. Models give later calls the same name again.
    /// The call that started it still runs when it begins; without one its step is known if no other has that name.
    /// A shell without `callID` is located by its `shell` entry in the session's message stream.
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
        let messages = read_all_messages(self, session)?;
        let began = if let Some(name) = of("callID") {
            let is_named = |other: &WorkKind| matches!(other, WorkKind::Tool { call, .. } if call == name);
            let mut now = at_work.iter().filter(|other| other.session == work.session && is_named(&other.kind));
            if let Some(call) = now.next() {
                return Ok(call.origin.clone().filter(|_| now.next().is_none()));
            }
            let mut matched = messages.iter().enumerate().filter(|(_, step)| {
                text(step, "type") == Some("assistant") && calls(step).any(|own| text(own, "id") == Some(name))
            });
            let Some((idx, step)) = matched.next().filter(|_| matched.next().is_none()) else {
                return Ok(None);
            };
            let Some(agent) = text(step, "agent").map(str::to_owned) else {
                return Ok(None);
            };
            Began { messages, place: Some(idx), agent, by_step: true, unplaced_prompt: None }
        } else {
            let mut matched = messages
                .iter()
                .enumerate()
                .filter(|(_, entry)| text(entry, "type") == Some("shell") && text(entry, "shellID") == Some(shell));
            let Some((idx, _)) = matched.next().filter(|_| matched.next().is_none()) else {
                return Ok(None);
            };
            let chat = read_info(self, session)?;
            let Some(agent) = went_by(&messages, &chat, Some(idx)) else { return Ok(None) };
            Began { messages, place: Some(idx), agent, by_step: false, unplaced_prompt: None }
        };
        Ok(self.traced(session, directory, began))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::CanonicalDirectory;
    use codepuppy_contracts::permissions::PermissionTier;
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

    /// The messages of each session, oldest first. The chat asked, switched outside the fence, then switched to work
    /// by itself; `ses_old` was sent out by the step that asked and went on for the one outside, `ses_new` was sent
    /// out by that one, `sh_user` was started by the user while outside, and `ses_command` was made by a command that
    /// left no call in `ses_chat`.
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
                shell_entry("msg_sh_user", 30, "sh_user"),
                user_prompt("msg_u2", 38),
                step("msg_out", 40, "codepuppy-unsandboxed", &["ses_new", "ses_old"]),
                switched(45, "codepuppy-unsandboxed", "build"),
                user_prompt("msg_u3", 48),
                step("msg_auto", 50, "build", &[]),
            ],
            "ses_old" => vec![step("msg_left", 20, "general", &[]), step("msg_on", 42, "general", &[])],
            "ses_new" => vec![step("msg_new", 43, "general", &["ses_deep"])],
            "ses_deep" => vec![step("msg_deep", 60, "general", &[])],
            "ses_command" | "ses_quiet_command" => vec![step("msg_command", 32, "reviewer", &[])],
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
            "ses_quiet_command" => (json!("ses_quiet"), 30, "reviewer"),
            _ => return None,
        };
        Some(json!({ "id": session, "parentID": parent, "agent": agent, "time": { "created": made },
            "location": { "directory": FOLDER } }))
    }

    /// Two messages to a page, so that every search has to turn some.
    fn page(session: &str, query: &str) -> Reply {
        let asked = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='));
        let mut found = messages(session);
        if let Some(kind) = asked("type") {
            found.retain(|message| message["type"] == kind);
        }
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
            // A command leaves no call: when the parent chat never switched, its single agent holds; when it switched,
            // no timestamp picks among switches and the stricter tier holds, and nobody drives it.
            ("ses_quiet_command", "msg_command", by("build", 2, false)),
            ("ses_command", "msg_command", by("codepuppy-ask", 2, false)),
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

    #[derive(Default)]
    struct ClockFixture {
        infos: std::collections::BTreeMap<String, Value>,
        chats: std::collections::BTreeMap<String, Vec<Value>>,
        shells: std::collections::BTreeMap<String, Value>,
    }

    fn clock_server(state: std::sync::Arc<std::sync::Mutex<ClockFixture>>) -> LoopbackServer {
        LoopbackServer::start(move |request| {
            let (path, query) = request.target.split_once('?').unwrap_or((&request.target, ""));
            let parts: Vec<&str> = path.split('/').skip(2).collect();
            let asked = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='));
            let fixture = state.lock().unwrap();
            let data = |found: Option<Value>| match found {
                Some(found) => Reply::Json(200, json!({ "data": found })),
                None => error(404, "SessionNotFoundError"),
            };
            match *parts.as_slice() {
                ["session", session] => data(fixture.infos.get(session).cloned()),
                ["session", session, "message"] => {
                    let mut found = fixture.chats.get(session).cloned().unwrap_or_default();
                    if let Some(kind) = asked("type") {
                        found.retain(|message| message["type"] == kind);
                    }
                    found.reverse();
                    let from: usize = asked("cursor").map_or(0, |cursor| cursor.parse().unwrap());
                    let next = (from + 2 < found.len()).then(|| (from + 2).to_string());
                    let page: Vec<_> = found.into_iter().skip(from).take(2).collect();
                    Reply::Json(200, json!({ "data": page, "cursor": { "next": next } }))
                }
                ["session", session, "message", id] => {
                    data(fixture.chats.get(session).and_then(|all| all.iter().find(|m| m["id"] == id).cloned()))
                }
                ["shell", shell] => data(fixture.shells.get(shell).cloned()),
                _ => error(404, "NotFound"),
            }
        })
    }

    fn shell_entry(id: &str, at: u64, shell_id: &str) -> Value {
        json!({
            "id": id,
            "type": "shell",
            "shellID": shell_id,
            "command": "curl https://example.com",
            "status": "running",
            "time": { "created": at },
        })
    }

    fn agent_for_tier(tier: PermissionTier) -> &'static str {
        tier.agent_name().unwrap_or("build")
    }

    #[test]
    fn ask_after_auto_with_clock_set_back_keeps_ask_tier() {
        use codepuppy_contracts::permissions::PermissionTier;
        use codepuppy_permissions::network_activity::{EngineWork, WorkReport};
        use codepuppy_permissions::unfence::EngineSessions;

        let mut done_auto = step("msg_a1", 2_100, "build", &[]);
        done_auto["time"]["completed"] = json!(2_200);
        let mut fixture = ClockFixture::default();
        fixture.infos.insert(
            "ses_chat".into(),
            json!({ "id": "ses_chat", "parentID": null, "agent": "codepuppy-ask", "time": { "created": 1_000 },
                "location": { "directory": FOLDER } }),
        );
        fixture.chats.insert(
            "ses_chat".into(),
            vec![
                user_prompt("msg_u1", 2_000),
                done_auto,
                switched(2_800, "build", "codepuppy-ask"),
                user_prompt("msg_u2", 3_000),
                // Wall clock jumped backward from 3_000 to 2_500 (after msg_u1=2_000, before msg_u2=3_000).
                step("msg_a2", 2_500, "codepuppy-ask", &[]),
            ],
        );

        let state = std::sync::Arc::new(std::sync::Mutex::new(fixture));
        let server = clock_server(state);
        let connections = EngineConnections::new();
        let engine = connections.open(external(&server, 1)).unwrap();

        let chat = SessionId::new("ses_chat").unwrap();
        let msg_u1 = MessageId::new("msg_u1").unwrap();
        let msg_u2 = MessageId::new("msg_u2").unwrap();
        let msg_a2 = MessageId::new("msg_a2").unwrap();

        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(PermissionTier::Auto), Some("build"), Some(&msg_u1));
        sessions.turn_ended(&chat, false);
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), Some(&msg_u2));

        let origin = engine.origin_of_call(&chat, FOLDER, &msg_a2).unwrap();
        let mut running = RunningWork::new(
            WorkKind::Tool {
                invocation: "inv_a2".into(),
                message: msg_a2,
                call: "call_a2".into(),
                tool: "shell".into(),
            },
            EgressSessionRef { generation: 1, session: chat, directory: CanonicalDirectory::new(FOLDER).unwrap() },
        );
        running.origin = Some(origin.clone());
        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::All(vec![running])));

        assert_eq!(
            (origin.prompt.as_ref().map(MessageId::as_str), sessions.tier_of(&origin), work.basis_by_step(&sessions)),
            (Some("msg_u2"), Some(PermissionTier::Ask), None),
        );

        // Where the user message in the chat was sent under Ask and a later switch before the step names
        // FullUnsandboxed, the stricter tier holds on the traced origin itself too.
        let mut mismatch = ClockFixture::default();
        mismatch.infos.insert(
            "ses_chat".into(),
            json!({ "id": "ses_chat", "parentID": null, "agent": "codepuppy-unsandboxed", "time": { "created": 100 },
                "location": { "directory": FOLDER } }),
        );
        mismatch.chats.insert(
            "ses_chat".into(),
            vec![
                user_prompt("msg_ask_first", 100),
                switched(200, "codepuppy-ask", "codepuppy-unsandboxed"),
                step("msg_wide_step", 300, "codepuppy-unsandboxed", &[]),
            ],
        );
        let mismatch_server = clock_server(std::sync::Arc::new(std::sync::Mutex::new(mismatch)));
        let mismatch_engine = connections.open(external(&mismatch_server, 2)).unwrap();
        let traced = mismatch_engine
            .origin_of_call(&SessionId::new("ses_chat").unwrap(), FOLDER, &MessageId::new("msg_wide_step").unwrap())
            .unwrap();
        assert_eq!(
            (traced.agent.as_str(), traced.prompt.as_ref().map(MessageId::as_str)),
            ("codepuppy-ask", Some("msg_ask_first"))
        );
    }

    #[test]
    fn continued_subagent_with_clock_set_back_takes_continuing_step() {
        use codepuppy_contracts::permissions::PermissionTier;
        use codepuppy_permissions::network_activity::{EngineWork, WorkReport};
        use codepuppy_permissions::unfence::{EngineSessions, UnfenceRefusal};

        let mut first_parent = step("msg_p1", 5_100, "codepuppy-unsandboxed", &["ses_sub"]);
        first_parent["time"]["completed"] = json!(5_300);
        let mut fixture = ClockFixture::default();
        fixture.infos.insert(
            "ses_chat".into(),
            json!({ "id": "ses_chat", "parentID": null, "agent": "codepuppy-ask", "time": { "created": 5_000 },
                "location": { "directory": FOLDER } }),
        );
        fixture.infos.insert(
            "ses_sub".into(),
            json!({ "id": "ses_sub", "parentID": "ses_chat", "agent": "general", "time": { "created": 5_150 },
                "location": { "directory": FOLDER } }),
        );
        fixture.chats.insert(
            "ses_chat".into(),
            vec![
                user_prompt("msg_u1", 5_000),
                first_parent,
                switched(6_000, "codepuppy-unsandboxed", "codepuppy-ask"),
                user_prompt("msg_u2", 6_100),
                // Continuing parent step created at 5_500, then clock jumps back further to 5_400 in child.
                step("msg_p2", 5_500, "codepuppy-ask", &["ses_sub"]),
            ],
        );
        fixture.chats.insert(
            "ses_sub".into(),
            vec![
                user_prompt("msg_sub_u1", 5_160),
                step("msg_sub_1", 5_200, "general", &[]),
                user_prompt("msg_sub_u2", 5_350),
                step("msg_sub_2", 5_400, "general", &[]),
            ],
        );

        let state = std::sync::Arc::new(std::sync::Mutex::new(fixture));
        let server = clock_server(state);
        let connections = EngineConnections::new();
        let engine = connections.open(external(&server, 1)).unwrap();

        let chat = SessionId::new("ses_chat").unwrap();
        let sub = SessionId::new("ses_sub").unwrap();
        let msg_u1 = MessageId::new("msg_u1").unwrap();
        let msg_u2 = MessageId::new("msg_u2").unwrap();
        let msg_sub_1 = MessageId::new("msg_sub_1").unwrap();
        let msg_sub_2 = MessageId::new("msg_sub_2").unwrap();

        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(PermissionTier::FullUnsandboxed), Some("codepuppy-unsandboxed"), Some(&msg_u1));
        sessions.turn_began(&sub);
        sessions.turn_ended(&chat, true);
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), Some(&msg_u2));

        let first = engine.origin_of_call(&sub, FOLDER, &msg_sub_1).unwrap();
        assert_eq!(
            (first.agent.as_str(), first.prompt.as_ref().map(MessageId::as_str)),
            ("codepuppy-unsandboxed", Some("msg_u1"))
        );

        let continued = engine.origin_of_call(&sub, FOLDER, &msg_sub_2).unwrap();
        let mut running = RunningWork::new(
            WorkKind::Tool {
                invocation: "inv_sub_2".into(),
                message: msg_sub_2,
                call: "call_sub_2".into(),
                tool: "shell".into(),
            },
            EgressSessionRef { generation: 1, session: sub, directory: CanonicalDirectory::new(FOLDER).unwrap() },
        );
        running.origin = Some(continued.clone());
        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::All(vec![running])));

        assert_eq!(
            (
                continued.agent.as_str(),
                continued.prompt.as_ref().map(MessageId::as_str),
                sessions.may_step_leave_fence("shell", &continued),
                work.basis_by_step(&sessions),
            ),
            ("codepuppy-ask", Some("msg_u2"), Err(UnfenceRefusal::Undeclared), None),
        );
    }

    #[test]
    fn users_own_shell_with_clock_set_back_takes_current_place_in_chat() {
        let mut fixture = ClockFixture::default();
        fixture.infos.insert(
            "ses_chat".into(),
            json!({ "id": "ses_chat", "parentID": null, "agent": "codepuppy-ask", "time": { "created": 5_000 },
                "location": { "directory": FOLDER } }),
        );
        fixture.chats.insert(
            "ses_chat".into(),
            vec![
                user_prompt("msg_u1", 5_000),
                step("msg_a1", 5_100, "codepuppy-unsandboxed", &[]),
                switched(6_000, "codepuppy-unsandboxed", "codepuppy-ask"),
                // User starts their own shell after switching to Ask, with wall clock set back to 1_000.
                shell_entry("msg_sh_back", 1_000, "sh_back"),
            ],
        );
        fixture
            .shells
            .insert("sh_back".into(), json!({ "metadata": { "sessionID": "ses_chat" }, "time": { "started": 1_000 } }));
        fixture.shells.insert(
            "sh_unplaced".into(),
            json!({ "metadata": { "sessionID": "ses_chat" }, "time": { "started": 1_000 } }),
        );

        let state = std::sync::Arc::new(std::sync::Mutex::new(fixture));
        let server = clock_server(state);
        let connections = EngineConnections::new();
        let engine = connections.open(external(&server, 1)).unwrap();

        let shell_work = |name: &str| {
            RunningWork::new(
                WorkKind::Shell(name.to_owned()),
                EgressSessionRef {
                    generation: 1,
                    session: SessionId::new("ses_chat").unwrap(),
                    directory: CanonicalDirectory::new(FOLDER).unwrap(),
                },
            )
        };
        let origin = engine.origin_of(&shell_work("sh_back"), &[]).unwrap();
        let mut sessions = codepuppy_permissions::unfence::EngineSessions::default();
        sessions.prompted(
            &SessionId::new("ses_chat").unwrap(),
            Some(PermissionTier::FullUnsandboxed),
            Some("codepuppy-unsandboxed"),
            Some(&MessageId::new("msg_u1").unwrap()),
        );
        sessions.turn_ended(&SessionId::new("ses_chat").unwrap(), false);
        assert_eq!(
            (origin.agent.as_str(), origin.is_driven, sessions.tier_of(&origin)),
            ("codepuppy-ask", false, Some(PermissionTier::Ask)),
        );
        assert_eq!(
            engine.origin_of(&shell_work("sh_unplaced"), &[]),
            None,
            "a shell without callID or place in the chat is unknown"
        );
    }

    #[test]
    fn walk_over_three_messages_steps_subagent_and_jumping_clock_is_never_wider() {
        use codepuppy_contracts::permissions::PermissionTier;
        use codepuppy_permissions::egress_documents::{EgressPassBasis, EgressPassSession, EgressPassTier};
        use codepuppy_permissions::network_activity::{EngineWork, WorkReport};
        use codepuppy_permissions::unfence::EngineSessions;

        let expected_basis = |session: EgressSessionRef, tier: PermissionTier| match tier {
            PermissionTier::ReadOnly | PermissionTier::Ask => None,
            PermissionTier::Auto => {
                EgressPassBasis::new(vec![EgressPassSession { session, tier: EgressPassTier::Allow }], 1)
            }
            PermissionTier::FullUnsandboxed => {
                EgressPassBasis::new(vec![EgressPassSession { session, tier: EgressPassTier::Unsandboxed }], 1)
            }
        };

        let clocks: [[u64; 15]; 3] = [
            [100, 110, 120, 130, 140, 200, 210, 220, 230, 240, 300, 310, 320, 330, 340],
            [9_000, 100, 8_500, 90, 8_000, 70, 7_500, 60, 7_000, 50, 6_500, 40, 6_000, 10, 5_500],
            [5_000, 4_000, 9_500, 1_000, 8_500, 500, 9_900, 200, 3_000, 50, 7_500, 25, 9_100, 5, 1_500],
        ];

        let state = std::sync::Arc::new(std::sync::Mutex::new(ClockFixture::default()));
        let server = clock_server(std::sync::Arc::clone(&state));
        let connections = EngineConnections::new();
        let engine = connections.open(external(&server, 1)).unwrap();

        let chat = SessionId::new("ses_chat").unwrap();
        let sub = SessionId::new("ses_sub").unwrap();
        let dir = CanonicalDirectory::new(FOLDER).unwrap();

        for &t1 in &PermissionTier::ALL {
            for &t2 in &PermissionTier::ALL {
                if t2 == t1 {
                    continue;
                }
                for &t3 in &PermissionTier::ALL {
                    if t3 == t1 || t3 == t2 {
                        continue;
                    }
                    let (a1, a2, a3) = (agent_for_tier(t1), agent_for_tier(t2), agent_for_tier(t3));
                    for clock in &clocks {
                        {
                            let mut fixture = state.lock().unwrap();
                            fixture.infos.clear();
                            fixture.chats.clear();
                            fixture.shells.clear();
                            fixture.infos.insert(
                                "ses_chat".into(),
                                json!({ "id": "ses_chat", "parentID": null, "agent": a3,
                                    "time": { "created": clock[0] }, "location": { "directory": FOLDER } }),
                            );
                            fixture.infos.insert(
                                "ses_sub".into(),
                                json!({ "id": "ses_sub", "parentID": "ses_chat", "agent": "general",
                                    "time": { "created": clock[2] }, "location": { "directory": FOLDER } }),
                            );
                            fixture.chats.insert(
                                "ses_chat".into(),
                                vec![
                                    user_prompt("msg_u1", clock[0]),
                                    step("msg_a1", clock[1], a1, &["ses_sub"]),
                                    shell_entry("msg_sh1", clock[4], "sh_u1"),
                                    switched(clock[5], a1, a2),
                                    user_prompt("msg_u2", clock[6]),
                                    step("msg_a2", clock[7], a2, &["ses_sub"]),
                                    step("msg_a2b", clock[10], a2, &[]),
                                    switched(clock[11], a2, a3),
                                    user_prompt("msg_u3", clock[12]),
                                    step("msg_a3", clock[13], a3, &[]),
                                    shell_entry("msg_sh3", clock[14], "sh_u3"),
                                ],
                            );
                            fixture.chats.insert(
                                "ses_sub".into(),
                                vec![
                                    user_prompt("msg_sub_u1", clock[2]),
                                    step("msg_sub_1", clock[3], "general", &[]),
                                    user_prompt("msg_sub_u2", clock[8]),
                                    step("msg_sub_2", clock[9], "general", &[]),
                                ],
                            );
                            fixture.shells.insert(
                                "sh_u1".into(),
                                json!({ "metadata": { "sessionID": "ses_chat" }, "time": { "started": clock[4] } }),
                            );
                            fixture.shells.insert(
                                "sh_u3".into(),
                                json!({ "metadata": { "sessionID": "ses_chat" }, "time": { "started": clock[14] } }),
                            );
                        }

                        let mut sessions = EngineSessions::default();
                        for (id, tier, agent, leaves) in
                            [("msg_u1", t1, a1, true), ("msg_u2", t2, a2, true), ("msg_u3", t3, a3, false)]
                        {
                            let msg = MessageId::new(id).unwrap();
                            sessions.prompted(&chat, Some(tier), Some(agent), Some(&msg));
                            sessions.turn_began(&sub);
                            sessions.turn_ended(&chat, leaves);
                        }

                        let check_work =
                            |running: RunningWork, expected: PermissionTier, is_driven: bool, label: &str| {
                                let session_ref = running.session.clone();
                                let origin = engine.origin_of(&running, &[]).unwrap();
                                let mut traced = running;
                                traced.origin = Some(origin.clone());
                                let mut work = EngineWork::default();
                                assert!(work.take(1, 1, WorkReport::All(vec![traced])));
                                let basis = work.basis_by_step(&sessions);
                                assert_eq!(
                                    basis,
                                    expected_basis(session_ref, expected),
                                    "{label} ({t1:?}->{t2:?}->{t3:?}, clock={clock:?}): expected {expected:?}"
                                );
                                if !is_driven || expected != PermissionTier::FullUnsandboxed {
                                    assert!(
                                        sessions.may_step_leave_fence("shell", &origin).is_err(),
                                        "{label} ({t1:?}->{t2:?}->{t3:?}, clock={clock:?}): {expected:?} left fence"
                                    );
                                }
                            };

                        let tool_in = |s: &SessionId, msg: &str| {
                            RunningWork::new(
                                WorkKind::Tool {
                                    invocation: format!("inv_{msg}"),
                                    message: MessageId::new(msg).unwrap(),
                                    call: format!("call_{msg}"),
                                    tool: "shell".into(),
                                },
                                EgressSessionRef { generation: 1, session: s.clone(), directory: dir.clone() },
                            )
                        };
                        let shell_in = |sh: &str| {
                            RunningWork::new(
                                WorkKind::Shell(sh.to_owned()),
                                EgressSessionRef { generation: 1, session: chat.clone(), directory: dir.clone() },
                            )
                        };

                        check_work(tool_in(&chat, "msg_a1"), t1, true, "msg_a1");
                        check_work(tool_in(&sub, "msg_sub_1"), t1, true, "msg_sub_1");
                        check_work(shell_in("sh_u1"), t1, false, "sh_u1");
                        check_work(tool_in(&chat, "msg_a2"), t2, true, "msg_a2");
                        check_work(tool_in(&chat, "msg_a2b"), t2, true, "msg_a2b");
                        check_work(tool_in(&sub, "msg_sub_2"), t2, true, "msg_sub_2");
                        check_work(tool_in(&chat, "msg_a3"), t3, true, "msg_a3");
                        check_work(shell_in("sh_u3"), t3, false, "sh_u3");
                    }
                }
            }
        }
    }
}
