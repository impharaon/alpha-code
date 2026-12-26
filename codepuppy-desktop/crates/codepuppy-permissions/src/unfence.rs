//! When one tool call may run outside the fence (ADR-051#sandbox).
//!
//! The user chooses that for a chat, by the agent it works with. The engine's extension asks again for
//! every single call of such a chat, and the host only lets the built-in tools through, only while it
//! knows the chat and only where somebody watches it. Whatever it does not know stays in the fence.
//!
//! Back in a fenced tier the host takes the right back itself, with the next turn: what runs in the process
//! of the engine is not asked to keep to that. A step that has begun and the subagents it drives keep the
//! tier they began in (SPEC-safety-4tier-scheme-b BR-02, AC-03). Which step that is the engine says for every
//! call ([`WorkOrigin`]): two steps of one chat may be at work at the same time, each in a tier of its own.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use codepuppy_contracts::entities::{MessageId, SessionId};
use codepuppy_contracts::permissions::PermissionTier;

/// The agent of a chat the user took out of the fence (`UNSANDBOXED_AGENT` of `permission-tier.ts`).
pub use codepuppy_contracts::permissions::UNSANDBOXED_AGENT;

/// The built-in tools that work on files and commands (`SESSION_TOOL_NAMES` of
/// `codepuppy-execution.ts`). No other tool ever leaves the fence.
pub const SESSION_TOOLS: [&str; 7] = ["shell", "read", "write", "edit", "patch", "glob", "grep"];

/// Why a call stays in the fence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UnfenceRefusal {
    #[error("only the built-in tools of a chat leave the fence")]
    OtherTool,
    #[error("the session is not one of the engine that asks")]
    UnknownSession,
    #[error("nobody watches an automation")]
    Automation,
    #[error("the user did not take the chat out of the fence")]
    Undeclared,
}

/// What a piece of work goes back to: the chat of the user it is done for, and the step there that began it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkOrigin {
    /// The session that does it and behind it those it works for, up to the chat of the user.
    pub lineage: Vec<SessionId>,
    /// The agent that step of the chat worked with, which stands for its tier.
    pub agent: String,
    /// A step called it, and every session on the way to it. What a command or the user started themselves goes by
    /// the tier of the chat then, and never leaves the fence (AC-12).
    pub is_driven: bool,
    /// The user prompt in the root chat (`lineage.last()`) that initiated this step (and any subagents it spawned).
    pub prompt: Option<MessageId>,
}

/// What the user last chose for a chat that is outside the fence.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    Outside,
    /// Back in the fence, with a prompt that waits for the turn that runs: this one, where its name is known.
    Back(Option<MessageId>),
}

/// Per-session state captured before sending a prompt so a definite send refusal leaves `EngineSessions` unchanged.
#[derive(Clone, Debug)]
pub struct PromptCheckpoint {
    session: SessionId,
    message: Option<MessageId>,
    was_first: bool,
    prev_tiers: Option<Vec<PermissionTier>>,
    prev_outside: Option<Choice>,
    prev_running: Option<PermissionTier>,
}

/// What the host knows of the sessions of one engine, for as long as that engine runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineSessions {
    /// The chats that are outside the fence.
    outside: BTreeMap<SessionId, Choice>,
    /// The sessions with a turn under way, subagents too. A prompt that was just sent counts for one.
    at_work: BTreeSet<SessionId>,
    /// The sessions that worked on outside the fence, by their chat, as the user took that one back.
    finishing: BTreeMap<SessionId, BTreeSet<SessionId>>,
    /// The tiers the user sent prompts in to each chat, the last one at the end.
    tiers: BTreeMap<SessionId, Vec<PermissionTier>>,
    /// Exact step tier bound to each `(chat_session, user_message_id)` submission.
    prompts: BTreeMap<(SessionId, MessageId), PermissionTier>,
    /// Tier of the step currently running in each chat session (preserved while later messages wait in the queue).
    running_tier: BTreeMap<SessionId, PermissionTier>,
    /// Queued `(message_id, tier)` entries submitted to a chat while an earlier step is still at work.
    waiting_tiers: BTreeMap<SessionId, VecDeque<(Option<MessageId>, PermissionTier)>>,
    /// Tiers of active subagent sessions whose parent chat already moved on to a later step.
    finishing_tiers: BTreeMap<SessionId, BTreeMap<SessionId, PermissionTier>>,
    unattended: BTreeSet<SessionId>,
}

impl EngineSessions {
    /// Like [`Self::prompted`], returning a [`PromptCheckpoint`] so a definite send refusal can roll back the
    /// speculative registration for `session`.
    pub fn prompted_with_checkpoint(
        &mut self,
        session: &SessionId,
        tier: Option<PermissionTier>,
        agent: Option<&str>,
        message: Option<&MessageId>,
    ) -> (bool, PromptCheckpoint) {
        let prev_tiers = self.tiers.get(session).cloned();
        let prev_outside = self.outside.get(session).cloned();
        let prev_running = self.running_tier.get(session).copied();
        let is_first = self.prompted(session, tier, agent, message);
        (
            is_first,
            PromptCheckpoint {
                session: session.clone(),
                message: message.cloned(),
                was_first: is_first,
                prev_tiers,
                prev_outside,
                prev_running,
            },
        )
    }

    /// Rolls back [`Self::prompted_with_checkpoint`] when the engine definitely refused to take the prompt.
    pub fn rollback_prompt(&mut self, checkpoint: PromptCheckpoint) {
        let PromptCheckpoint { session, message, was_first, prev_tiers, prev_outside, prev_running } = checkpoint;
        if let Some(msg) = &message {
            self.prompts.remove(&(session.clone(), msg.clone()));
        }
        if was_first {
            let has_waiting = self.waiting_tiers.get(&session).is_some_and(|q| !q.is_empty());
            if !has_waiting {
                self.at_work.remove(&session);
                match prev_running {
                    Some(prev) => {
                        self.running_tier.insert(session.clone(), prev);
                    }
                    None => {
                        self.running_tier.remove(&session);
                    }
                }
                match prev_outside {
                    Some(prev) => {
                        self.outside.insert(session.clone(), prev);
                    }
                    None => {
                        self.outside.remove(&session);
                    }
                }
                match prev_tiers {
                    Some(prev) => {
                        self.tiers.insert(session, prev);
                    }
                    None => {
                        self.tiers.remove(&session);
                    }
                }
            } else if let Some((_, next_tier)) = self.waiting_tiers.get_mut(&session).and_then(VecDeque::pop_front) {
                self.running_tier.insert(session, next_tier);
            }
        } else {
            if let Some(queue) = self.waiting_tiers.get_mut(&session) {
                if let Some(pos) = queue.iter().rposition(|(queued, _)| *queued == message) {
                    queue.remove(pos);
                }
                if queue.is_empty() {
                    self.waiting_tiers.remove(&session);
                }
            }
            if !self.waiting_tiers.contains_key(&session) {
                match prev_outside {
                    Some(prev) => {
                        self.outside.insert(session.clone(), prev);
                    }
                    None => {
                        self.outside.remove(&session);
                    }
                }
                match prev_tiers {
                    Some(prev) => {
                        self.tiers.insert(session, prev);
                    }
                    None => {
                        self.tiers.remove(&session);
                    }
                }
            }
        }
    }

    /// The user sends a prompt to `session`, in `tier` (from the submission, when known) and for `agent` to work on:
    /// `message`, unless the engine is the one to name it. `true` when the turn it asks for is the only one of that
    /// session by now.
    ///
    /// When `tier` is given by the submission it counts directly (including [`PermissionTier::Auto`] with a picked
    /// agent such as `plan` or an extension's agent). The agent's name counts only where no submission tier is given,
    /// and there an unknown agent defaults to [`PermissionTier::Ask`], never [`PermissionTier::Auto`].
    pub fn prompted(
        &mut self,
        session: &SessionId,
        tier: Option<PermissionTier>,
        agent: Option<&str>,
        message: Option<&MessageId>,
    ) -> bool {
        let resolved = tier.or_else(|| agent.and_then(PermissionTier::named_by_agent));
        let chosen = self.tiers.entry(session.clone()).or_default();
        if let Some(resolved) = resolved {
            chosen.retain(|earlier| *earlier != resolved);
            chosen.push(resolved);
        } else if chosen.is_empty() {
            chosen.push(PermissionTier::Ask);
        }
        let step_tier = resolved.or_else(|| chosen.last().copied()).unwrap_or(PermissionTier::Ask);
        if let Some(msg) = message {
            self.prompts.insert((session.clone(), msg.clone()), step_tier);
        }
        let is_first = self.at_work.insert(session.clone());
        if is_first {
            self.running_tier.insert(session.clone(), step_tier);
            self.waiting_tiers.remove(session);
        } else {
            self.waiting_tiers.entry(session.clone()).or_default().push_back((message.cloned(), step_tier));
        }
        let is_outside = resolved == Some(PermissionTier::FullUnsandboxed) || agent == Some(UNSANDBOXED_AGENT);
        if is_outside {
            self.outside.insert(session.clone(), Choice::Outside);
        } else if is_first {
            self.take_back(session);
        } else if let Some(choice) = self.outside.get_mut(session) {
            *choice = Choice::Back(message.cloned());
        }
        is_first
    }

    pub fn turn_began(&mut self, session: &SessionId) {
        self.at_work.insert(session.clone());
    }

    fn preserve_finishing_tier(&mut self, chat: &SessionId) {
        let Some(previous) = self.running_tier.get(chat).copied() else { return };
        let others: Vec<_> = self.at_work.iter().filter(|session| *session != chat).cloned().collect();
        if others.is_empty() {
            return;
        }
        let map = self.finishing_tiers.entry(chat.clone()).or_default();
        for child in others {
            map.entry(child).or_insert(previous);
        }
    }

    /// The engine takes `message` up, which waited in `session`. The step before it is over.
    pub fn taken_up(&mut self, session: &SessionId, message: &str) {
        if let Some(Choice::Back(back)) = self.outside.get(session)
            && back.as_ref().is_none_or(|back| back.as_str() == message)
        {
            self.take_back(session);
        }
        let mut next_tier = None;
        if let Some(queue) = self.waiting_tiers.get_mut(session) {
            if let Some(pos) =
                queue.iter().position(|(queued, _)| queued.as_ref().is_none_or(|id| id.as_str() == message))
            {
                for _ in 0..=pos {
                    next_tier = queue.pop_front().map(|(_, tier)| tier);
                }
            }
            if queue.is_empty() {
                self.waiting_tiers.remove(session);
            }
        }
        if let Some(tier) = next_tier {
            self.preserve_finishing_tier(session);
            self.running_tier.insert(session.clone(), tier);
        } else if let Ok(msg_id) = MessageId::new(message)
            && let Some(tier) = self.prompts.get(&(session.clone(), msg_id)).copied()
        {
            self.preserve_finishing_tier(session);
            self.running_tier.insert(session.clone(), tier);
        }
    }

    /// The turn of `session` ended. What it started may work on, as `leaves_work` says, and wakes it again.
    pub fn turn_ended(&mut self, session: &SessionId, leaves_work: bool) {
        self.at_work.remove(session);
        if matches!(self.outside.get(session), Some(Choice::Back(_))) {
            self.take_back(session);
        }
        if let Some(mut queue) = self.waiting_tiers.remove(session)
            && let Some((_, tier)) = queue.pop_back()
        {
            self.preserve_finishing_tier(session);
            self.running_tier.insert(session.clone(), tier);
        }
        if !leaves_work {
            self.finishing.values_mut().for_each(|finishing| {
                finishing.remove(session);
            });
            self.finishing_tiers.values_mut().for_each(|finishing| {
                finishing.remove(session);
            });
            self.finishing_tiers.retain(|_, finishing| !finishing.is_empty());
        }
    }

    /// `chat` is in the fence from now on. The subagents that are at work finish as they began.
    fn take_back(&mut self, chat: &SessionId) {
        if self.outside.remove(chat).is_some() {
            let others = self.at_work.iter().filter(|session| *session != chat);
            self.finishing.entry(chat.clone()).or_default().extend(others.cloned());
        }
    }

    /// The sessions that run without anybody to ask, in place of those before.
    pub fn set_unattended(&mut self, sessions: impl IntoIterator<Item = SessionId>) {
        self.unattended = sessions.into_iter().collect();
    }

    /// The tier the first session of `lineage` works in: that of the nearest chat the user sent a prompt to.
    /// What runs unattended works without asking. `None` when this host sent none of them anything.
    pub fn tier(&self, lineage: &[SessionId]) -> Option<PermissionTier> {
        if lineage.iter().any(|session| self.unattended.contains(session)) {
            return Some(PermissionTier::Auto);
        }
        self.chosen(lineage)?.last().copied()
    }

    /// The tiers the user chose for the nearest chat of `lineage` they sent a prompt to.
    fn chosen(&self, lineage: &[SessionId]) -> Option<&Vec<PermissionTier>> {
        lineage.iter().find_map(|session| self.tiers.get(session))
    }

    /// The tier the work of `origin` is done in: that of the step it goes back to, whatever was chosen for the chat
    /// since. One that lets work go on without asking counts only where the user chose it for that chat. Any other
    /// agent (one of an extension, of a command, a subagent, or empty) carries no tier of its own and keeps the tier
    /// of the message that started its step (inherited by its subagents), or [`PermissionTier::Ask`] when unknown —
    /// never [`PermissionTier::Auto`].
    pub fn tier_of(&self, origin: &WorkOrigin) -> Option<PermissionTier> {
        if origin.lineage.iter().any(|session| self.unattended.contains(session)) {
            return Some(PermissionTier::Auto);
        }
        let chosen = self.chosen(&origin.lineage)?;
        if let Some(prompt) = &origin.prompt
            && let Some(of_prompt) = origin
                .lineage
                .iter()
                .rev()
                .find_map(|session| self.prompts.get(&(session.clone(), prompt.clone())).copied())
        {
            return Some(of_prompt);
        }
        match PermissionTier::named_by_agent(&origin.agent) {
            Some(of_step @ (PermissionTier::ReadOnly | PermissionTier::Ask)) => Some(of_step),
            Some(of_step) if chosen.contains(&of_step) => Some(of_step),
            _ => {
                if let Some(root) = origin.lineage.last() {
                    if let Some(finishing) = self.finishing_tiers.get(root)
                        && let Some(of_child) =
                            origin.lineage.iter().find_map(|session| finishing.get(session).copied())
                    {
                        return Some(of_child);
                    }
                    if let Some(running) = self.running_tier.get(root).copied() {
                        return Some(running);
                    }
                }
                Some(chosen.last().copied().unwrap_or(PermissionTier::Ask))
            }
        }
    }

    /// Whether one call of `tool` that goes back to `origin` may leave the fence: the chat is out of it, and the
    /// very step the call goes back to began that way. A step from before the user took the chat out is not, nor is
    /// a subagent it left behind, and one that continues such a subagent goes by itself.
    pub fn may_step_leave_fence(&self, tool: &str, origin: &WorkOrigin) -> Result<(), UnfenceRefusal> {
        self.may_leave_fence(tool, &origin.lineage)?;
        let is_outside = origin.is_driven && origin.agent == UNSANDBOXED_AGENT;
        if is_outside { Ok(()) } else { Err(UnfenceRefusal::Undeclared) }
    }

    /// Whether one call of `tool` may leave the fence. `lineage` is the session that makes it and the
    /// ones it works for, up to the chat of the user: a subagent goes by the choice for that chat.
    fn may_leave_fence(&self, tool: &str, lineage: &[SessionId]) -> Result<(), UnfenceRefusal> {
        if !SESSION_TOOLS.contains(&tool) {
            return Err(UnfenceRefusal::OtherTool);
        }
        if lineage.iter().any(|session| self.unattended.contains(session)) {
            return Err(UnfenceRefusal::Automation);
        }
        let root = lineage.last().ok_or(UnfenceRefusal::UnknownSession)?;
        let finishing = self.finishing.get(root);
        let finishes = |session| finishing.is_some_and(|finishing: &BTreeSet<SessionId>| finishing.contains(session));
        if self.outside.contains_key(root) || lineage.iter().any(finishes) {
            Ok(())
        } else {
            Err(UnfenceRefusal::Undeclared)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn session(id: &str) -> SessionId {
        SessionId::new(id).unwrap()
    }

    fn message(id: &str) -> MessageId {
        MessageId::new(id).unwrap()
    }

    /// A chat whose turn outside the fence runs, with a subagent at work.
    fn at_work_outside(chat: &SessionId, child: &SessionId) -> EngineSessions {
        let mut sessions = EngineSessions::default();
        assert!(sessions.prompted(
            chat,
            Some(PermissionTier::FullUnsandboxed),
            Some(UNSANDBOXED_AGENT),
            Some(&message("msg_out"))
        ));
        sessions.turn_began(chat);
        sessions.taken_up(chat, "msg_out");
        sessions.turn_began(child);
        sessions
    }

    #[test]
    fn only_a_built_in_tool_of_a_chat_the_user_took_out_leaves_the_fence() {
        let (chat, child, other) = (session("ses_chat"), session("ses_child"), session("ses_other"));
        let mut sessions = EngineSessions::default();
        assert_eq!(sessions.may_leave_fence("shell", std::slice::from_ref(&chat)), Err(UnfenceRefusal::Undeclared));
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), None);
        sessions.prompted(&chat, Some(PermissionTier::Auto), None, None);
        assert_eq!(sessions.may_leave_fence("shell", std::slice::from_ref(&chat)), Err(UnfenceRefusal::Undeclared));

        sessions.prompted(&chat, Some(PermissionTier::FullUnsandboxed), Some(UNSANDBOXED_AGENT), None);
        for tool in SESSION_TOOLS {
            assert_eq!(sessions.may_leave_fence(tool, std::slice::from_ref(&chat)), Ok(()), "{tool}");
        }
        for tool in ["webfetch", "subagent", "mcp_notes_read", "Shell", ""] {
            assert_eq!(
                sessions.may_leave_fence(tool, std::slice::from_ref(&chat)),
                Err(UnfenceRefusal::OtherTool),
                "{tool}"
            );
        }
        // A subagent goes by its chat, and by no session in between.
        assert_eq!(sessions.may_leave_fence("write", &[child.clone(), chat.clone()]), Ok(()));
        assert_eq!(sessions.may_leave_fence("write", &[chat.clone(), other]), Err(UnfenceRefusal::Undeclared));
        assert_eq!(sessions.may_leave_fence("write", &[]), Err(UnfenceRefusal::UnknownSession));
    }

    #[test]
    fn a_chat_is_in_the_fence_again_with_the_next_turn_after_the_user_went_back() {
        let chat = session("ses_chat");
        let writes = |sessions: &EngineSessions| sessions.may_leave_fence("write", std::slice::from_ref(&chat));
        for (tier, back) in [
            (PermissionTier::ReadOnly, Some("codepuppy-readonly")),
            (PermissionTier::Ask, Some("codepuppy-ask")),
            (PermissionTier::Auto, None),
        ] {
            let mut sessions = EngineSessions::default();
            sessions.prompted(
                &chat,
                Some(PermissionTier::FullUnsandboxed),
                Some(UNSANDBOXED_AGENT),
                Some(&message("msg_out")),
            );
            sessions.taken_up(&chat, "msg_out");
            sessions.turn_ended(&chat, false);
            assert_eq!(writes(&sessions), Ok(()), "what it left running still works for it");
            assert!(sessions.prompted(&chat, Some(tier), back, Some(&message("msg_back"))));
            assert_eq!(writes(&sessions), Err(UnfenceRefusal::Undeclared), "{back:?}");
            // And out of it once more.
            sessions.prompted(
                &chat,
                Some(PermissionTier::FullUnsandboxed),
                Some(UNSANDBOXED_AGENT),
                Some(&message("msg_again")),
            );
            sessions.taken_up(&chat, "msg_back");
            assert_eq!(writes(&sessions), Ok(()));
        }
    }

    #[test]
    fn a_step_that_has_begun_keeps_its_tier_and_so_do_its_subagents() {
        let (chat, child) = (session("ses_chat"), session("ses_child"));
        let writes = |sessions: &EngineSessions| sessions.may_leave_fence("write", std::slice::from_ref(&chat));
        let lineage = [child.clone(), chat.clone()];
        for name in [Some(message("msg_back")), None] {
            let mut sessions = at_work_outside(&chat, &child);
            assert!(!sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), name.as_ref()));
            assert_eq!(writes(&sessions), Ok(()), "the prompt waits, and the step before it runs");
            if name.is_some() {
                sessions.taken_up(&chat, "msg_other");
                assert_eq!(writes(&sessions), Ok(()), "another one is not it");
            }
            sessions.taken_up(&chat, "msg_back");
            assert_eq!(writes(&sessions), Err(UnfenceRefusal::Undeclared), "the same turn goes on in the fence");
            assert_eq!(sessions.may_leave_fence("write", &lineage), Ok(()), "its subagent finishes as it began");
            let grandchild = session("ses_grandchild");
            assert_eq!(sessions.may_leave_fence("write", &[grandchild, child.clone(), chat.clone()]), Ok(()));

            sessions.turn_ended(&child, true);
            assert_eq!(sessions.may_leave_fence("write", &lineage), Ok(()), "a command of it runs and wakes it");
            sessions.turn_ended(&child, false);
            assert_eq!(sessions.may_leave_fence("write", &lineage), Err(UnfenceRefusal::Undeclared));
        }
    }

    #[test]
    fn a_prompt_that_was_never_taken_up_brings_the_chat_back_at_the_end_of_its_turn() {
        let (chat, child, stranger) = (session("ses_chat"), session("ses_child"), session("ses_stranger"));
        let mut sessions = at_work_outside(&chat, &child);
        sessions.turn_began(&stranger);
        sessions.prompted(
            &chat,
            Some(PermissionTier::ReadOnly),
            Some("codepuppy-readonly"),
            Some(&message("msg_withdrawn")),
        );
        sessions.turn_ended(&chat, false);
        assert_eq!(sessions.may_leave_fence("shell", std::slice::from_ref(&chat)), Err(UnfenceRefusal::Undeclared));
        assert_eq!(sessions.may_leave_fence("shell", &[child, chat]), Ok(()));
        // One that worked at the same time for another chat has nothing of this.
        let other = [stranger, session("ses_other")];
        assert_eq!(sessions.may_leave_fence("shell", &other), Err(UnfenceRefusal::Undeclared));
    }

    #[test]
    fn a_subagent_works_in_the_tier_of_its_chat() {
        let (chat, child) = (session("ses_chat"), session("ses_child"));
        let lineage = [child.clone(), chat.clone()];
        let mut sessions = EngineSessions::default();
        assert_eq!(sessions.tier(&lineage), None);
        for (agent, tier) in [
            (Some("codepuppy-ask"), PermissionTier::Ask),
            (Some("reviewer"), PermissionTier::Auto),
            (Some(UNSANDBOXED_AGENT), PermissionTier::FullUnsandboxed),
            (Some("codepuppy-readonly"), PermissionTier::ReadOnly),
        ] {
            sessions.prompted(&chat, Some(tier), agent, None);
            assert_eq!(sessions.tier(&lineage), Some(tier));
        }
        sessions.set_unattended([chat]);
        assert_eq!(sessions.tier(&lineage), Some(PermissionTier::Auto));
        assert_eq!(sessions.tier(&[]), None);
    }

    #[test]
    fn auto_with_picked_agent_passes_public_egress_while_unknown_without_submission_asks() {
        use crate::egress_documents::EgressSessionRef;
        use crate::network_activity::{EngineWork, RunningWork, WorkKind, WorkReport};
        use codepuppy_contracts::entities::CanonicalDirectory;

        let dir = CanonicalDirectory::new("/w").unwrap();
        let running = |chat: &SessionId, agent: &str, prompt: Option<MessageId>| RunningWork {
            kind: WorkKind::Tool {
                invocation: format!("inv_{agent}"),
                message: message("msg_call"),
                call: "call_1".into(),
                tool: "shell".into(),
            },
            session: EgressSessionRef { generation: 1, session: chat.clone(), directory: dir.clone() },
            origin: Some(WorkOrigin { lineage: vec![chat.clone()], agent: agent.to_owned(), is_driven: true, prompt }),
        };

        // 1) New chat in Auto with a picked agent (`plan`, extension `reviewer`): public egress passes without asking.
        for picked in ["plan", "reviewer"] {
            let chat = session(&format!("ses_auto_{picked}"));
            let mut sessions = EngineSessions::default();
            sessions.prompted(&chat, Some(PermissionTier::Auto), Some(picked), Some(&message("msg_1")));
            assert_eq!(sessions.tier(std::slice::from_ref(&chat)), Some(PermissionTier::Auto), "{picked}");
            let mut work = EngineWork::default();
            assert!(work.take(1, 1, WorkReport::All(vec![running(&chat, picked, Some(message("msg_1")))])));
            assert!(work.basis_by_step(&sessions).is_some(), "Auto with {picked} must not ask for public connections");
        }

        // 2) Upgrading Ask -> Auto with a picked agent also passes public egress without asking.
        let chat = session("ses_upgrade");
        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), Some(&message("msg_ask")));
        sessions.turn_ended(&chat, false);
        sessions.prompted(&chat, Some(PermissionTier::Auto), Some("plan"), Some(&message("msg_plan")));
        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::All(vec![running(&chat, "plan", Some(message("msg_plan")))])));
        assert!(work.basis_by_step(&sessions).is_some(), "upgrading to Auto with plan must pass public connections");

        // 3) Without a submission tier of ours (`None`), an unknown agent or `None` defaults to Ask, never Auto.
        for agent in [Some("reviewer"), Some("plan"), None] {
            let chat = session("ses_no_sub");
            let mut sessions = EngineSessions::default();
            sessions.prompted(&chat, None, agent, Some(&message("msg_unknown")));
            assert_eq!(sessions.tier(std::slice::from_ref(&chat)), Some(PermissionTier::Ask), "{agent:?}");
            let mut work = EngineWork::default();
            assert!(work.take(
                1,
                1,
                WorkReport::All(vec![running(&chat, agent.unwrap_or("reviewer"), Some(message("msg_unknown")))])
            ));
            assert_eq!(work.basis_by_step(&sessions), None, "no submission tier ({agent:?}) must ask");
        }

        // 4) Item 6: a running step started in Auto with a picked agent (`plan`) and its subagent keep Auto even
        // when a later message in the same chat submits Ask before the running step has ended; and a refused send
        // rolls back without changing the running or next tier.
        let (chat, child) = (session("ses_running_plan"), session("ses_running_plan_child"));
        let mut sessions = EngineSessions::default();
        assert!(sessions.prompted(&chat, Some(PermissionTier::Auto), Some("plan"), Some(&message("msg_auto_plan"))));
        sessions.turn_began(&chat);
        sessions.turn_began(&child);
        let parent_work = running(&chat, "plan", Some(message("msg_auto_plan")));
        let child_work = RunningWork {
            kind: WorkKind::Tool {
                invocation: String::from("inv_child"),
                message: message("msg_child_call"),
                call: String::from("call_child"),
                tool: String::from("shell"),
            },
            session: EgressSessionRef { generation: 1, session: child.clone(), directory: dir.clone() },
            origin: Some(WorkOrigin {
                lineage: vec![child.clone(), chat.clone()],
                agent: String::from("plan"),
                is_driven: true,
                prompt: Some(message("msg_auto_plan")),
            }),
        };
        let mut work = EngineWork::default();
        assert!(work.take(1, 1, WorkReport::All(vec![parent_work, child_work.clone()])));
        assert!(work.basis_by_step(&sessions).is_some());
        // A refused prompt rolls back cleanly without polluting the chat's tiers.
        let (_, refused_cp) = sessions.prompted_with_checkpoint(
            &chat,
            Some(PermissionTier::ReadOnly),
            Some("codepuppy-readonly"),
            Some(&message("msg_refused")),
        );
        sessions.rollback_prompt(refused_cp);
        assert_eq!(sessions.tier(std::slice::from_ref(&chat)), Some(PermissionTier::Auto));
        // Later message in the same chat lowers tier to Ask while the first step is still running:
        assert!(!sessions.prompted(
            &chat,
            Some(PermissionTier::Ask),
            Some("codepuppy-ask"),
            Some(&message("msg_next_ask"))
        ));
        assert!(
            work.basis_by_step(&sessions).is_some(),
            "running Auto step with picked agent and its subagent must keep Auto when a later message queues Ask"
        );
        // Even after `msg_next_ask` is taken up, the lingering subagent of `msg_auto_plan` keeps Auto while the new
        // step of `msg_next_ask` runs in Ask!
        sessions.taken_up(&chat, "msg_next_ask");
        assert_eq!(sessions.tier_of(child_work.origin.as_ref().unwrap()), Some(PermissionTier::Auto));
        let next_step = running(&chat, "reviewer", Some(message("msg_next_ask")));
        assert_eq!(sessions.tier_of(next_step.origin.as_ref().unwrap()), Some(PermissionTier::Ask));
    }

    fn from(step: &str, lineage: &[&SessionId]) -> WorkOrigin {
        let lineage = lineage.iter().map(|session| (*session).clone()).collect();
        WorkOrigin { lineage, agent: step.to_owned(), is_driven: true, prompt: None }
    }

    /// `steps`, `sameRoot`, `driven` and `staleChild` of the permission acceptance: the chat is outside the fence
    /// now, and beside its new step work goes on that an earlier one began.
    #[test]
    fn a_call_leaves_the_fence_by_the_step_it_goes_back_to_and_not_by_what_the_chat_is_now() {
        let (chat, child) = (session("ses_chat"), session("ses_child"));
        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), Some(&message("msg_ask")));
        sessions.turn_began(&child);
        sessions.prompted(
            &chat,
            Some(PermissionTier::FullUnsandboxed),
            Some(UNSANDBOXED_AGENT),
            Some(&message("msg_out")),
        );
        let asks = |sessions: &EngineSessions, step: &str, lineage: &[&SessionId]| {
            sessions.may_step_leave_fence("write", &from(step, lineage))
        };
        assert_eq!(asks(&sessions, UNSANDBOXED_AGENT, &[&chat]), Ok(()));
        assert_eq!(asks(&sessions, UNSANDBOXED_AGENT, &[&child, &chat]), Ok(()), "its own subagent");
        for step in ["codepuppy-ask", "codepuppy-readonly", "build", "reviewer", ""] {
            assert_eq!(asks(&sessions, step, &[&chat]), Err(UnfenceRefusal::Undeclared), "{step}");
            assert_eq!(asks(&sessions, step, &[&child, &chat]), Err(UnfenceRefusal::Undeclared), "{step}");
        }
        let by_command = WorkOrigin { is_driven: false, ..from(UNSANDBOXED_AGENT, &[&child, &chat]) };
        assert_eq!(sessions.may_step_leave_fence("write", &by_command), Err(UnfenceRefusal::Undeclared));
        let other_tool = sessions.may_step_leave_fence("webfetch", &from(UNSANDBOXED_AGENT, &[&chat]));
        assert_eq!(other_tool, Err(UnfenceRefusal::OtherTool));

        // Back in the fence: the subagent the step outside of it began finishes as it began, the next step does not
        // leave, and an agent that turned itself back is not believed.
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), Some(&message("msg_back")));
        sessions.taken_up(&chat, "msg_back");
        assert_eq!(asks(&sessions, UNSANDBOXED_AGENT, &[&child, &chat]), Ok(()));
        assert_eq!(asks(&sessions, "codepuppy-ask", &[&child, &chat]), Err(UnfenceRefusal::Undeclared), "continued");
        for step in ["codepuppy-ask", UNSANDBOXED_AGENT] {
            assert_eq!(asks(&sessions, step, &[&chat]), Err(UnfenceRefusal::Undeclared), "{step}");
        }
    }

    #[test]
    fn work_is_done_in_the_tier_of_its_step_as_far_as_the_user_chose_it_for_that_chat() {
        let (chat, child) = (session("ses_chat"), session("ses_child"));
        let mut sessions = EngineSessions::default();
        let tier = |sessions: &EngineSessions, step: &str| sessions.tier_of(&from(step, &[&child, &chat]));
        assert_eq!(tier(&sessions, "build"), None, "nobody sent it anything");
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), None);
        for step in ["build", "reviewer", UNSANDBOXED_AGENT] {
            assert_eq!(tier(&sessions, step), Some(PermissionTier::Ask), "{step}: the user never chose that");
        }
        sessions.prompted(&chat, Some(PermissionTier::Auto), None, None);
        for (step, works_in) in [
            ("codepuppy-ask", PermissionTier::Ask),
            ("codepuppy-readonly", PermissionTier::ReadOnly),
            ("build", PermissionTier::Auto),
        ] {
            assert_eq!(tier(&sessions, step), Some(works_in), "{step}");
        }
        sessions.prompted(&chat, Some(PermissionTier::Ask), Some("codepuppy-ask"), None);
        assert_eq!(tier(&sessions, "build"), Some(PermissionTier::Auto), "what began by itself goes on by itself");
        assert_eq!(tier(&sessions, "codepuppy-ask"), Some(PermissionTier::Ask));
        sessions.set_unattended([chat.clone()]);
        assert_eq!(tier(&sessions, "codepuppy-ask"), Some(PermissionTier::Auto));
    }

    /// `steps`, `sameRoot`, `driven`, `subcommand`: an extension agent, a command and a subagent carry no tier
    /// of their own. Downgrading `Auto -> Ask -> ReadOnly` keeps them at the downgraded tier, never back at `Auto`,
    /// an unknown chat asks instead of running as `Auto`, and none of them may write or run a command outside the fence.
    #[test]
    fn non_tier_agents_follow_downgrades_from_auto_to_ask_and_read_only_and_never_escalate() {
        use crate::egress_documents::EgressSessionRef;
        use crate::network_activity::{EngineWork, RunningWork, WorkKind, WorkReport};
        use codepuppy_contracts::entities::CanonicalDirectory;

        let chat = session("ses_chat");
        let cmd = session("ses_cmd");
        let sub = session("ses_sub");
        let fresh = session("ses_fresh");
        let dir = CanonicalDirectory::new("/w").unwrap();

        let kinds = [
            (
                "extension",
                WorkOrigin { lineage: vec![chat.clone()], agent: "reviewer".into(), is_driven: true, prompt: None },
            ),
            (
                "command",
                WorkOrigin {
                    lineage: vec![cmd.clone(), chat.clone()],
                    agent: "review".into(),
                    is_driven: false,
                    prompt: None,
                },
            ),
            (
                "subagent",
                WorkOrigin {
                    lineage: vec![sub.clone(), chat.clone()],
                    agent: "general".into(),
                    is_driven: true,
                    prompt: None,
                },
            ),
        ];

        // Unknown / brand-new chat prompted with a non-tier agent (and no submission tier) must ask, never Auto.
        let mut unknown = EngineSessions::default();
        unknown.prompted(&fresh, None, Some("reviewer"), Some(&message("msg_unknown")));
        let unknown_origin =
            WorkOrigin { lineage: vec![fresh.clone()], agent: "reviewer".into(), is_driven: true, prompt: None };
        assert_eq!(unknown.tier(std::slice::from_ref(&fresh)), Some(PermissionTier::Ask));
        assert_eq!(unknown.tier_of(&unknown_origin), Some(PermissionTier::Ask));
        assert_eq!(unknown.may_step_leave_fence("write", &unknown_origin), Err(UnfenceRefusal::Undeclared));
        assert_eq!(unknown.may_step_leave_fence("shell", &unknown_origin), Err(UnfenceRefusal::Undeclared));

        let mut sessions = EngineSessions::default();
        // Step 1: Automatic.
        sessions.prompted(&chat, Some(PermissionTier::Auto), None, Some(&message("msg_auto")));
        for (kind, origin) in &kinds {
            assert_eq!(sessions.tier_of(origin), Some(PermissionTier::Auto), "auto/{kind}");
            assert_eq!(sessions.may_step_leave_fence("write", origin), Err(UnfenceRefusal::Undeclared), "auto/{kind}");
            assert_eq!(sessions.may_step_leave_fence("shell", origin), Err(UnfenceRefusal::Undeclared), "auto/{kind}");
        }

        // Step 2: Downgrade Auto -> Ask, then Step 3: Downgrade Ask -> ReadOnly (sequential turns).
        for (label, tier_agent, expected) in [
            ("ask", "codepuppy-ask", PermissionTier::Ask),
            ("readonly", "codepuppy-readonly", PermissionTier::ReadOnly),
        ] {
            sessions.turn_ended(&chat, false);
            sessions.prompted(&chat, Some(expected), Some(tier_agent), Some(&message(&format!("msg_{label}"))));
            for (kind, origin) in &kinds {
                assert_eq!(sessions.tier_of(origin), Some(expected), "{label}/{kind} before non-tier prompt");
                // Sending a prompt that names a non-tier agent without a submission tier must not overwrite with Auto.
                sessions.turn_ended(&chat, false);
                sessions.prompted(&chat, None, Some(&origin.agent), Some(&message(&format!("msg_{label}_{kind}"))));
                assert_eq!(sessions.tier_of(origin), Some(expected), "{label}/{kind} after non-tier prompt");
                assert_eq!(
                    sessions.may_step_leave_fence("write", origin),
                    Err(UnfenceRefusal::Undeclared),
                    "{label}/{kind} write"
                );
                assert_eq!(
                    sessions.may_step_leave_fence("shell", origin),
                    Err(UnfenceRefusal::Undeclared),
                    "{label}/{kind} shell"
                );

                let mut work = EngineWork::default();
                let running = RunningWork {
                    kind: WorkKind::Tool {
                        invocation: format!("inv_{label}_{kind}"),
                        message: message("msg_call"),
                        call: "call_1".into(),
                        tool: "shell".into(),
                    },
                    session: EgressSessionRef {
                        generation: 1,
                        session: origin.lineage[0].clone(),
                        directory: dir.clone(),
                    },
                    origin: Some(origin.clone()),
                };
                assert!(work.take(1, 1, WorkReport::All(vec![running])));
                assert_eq!(
                    work.basis_by_step(&sessions),
                    None,
                    "{label}/{kind} must ask for network connections, not auto-allow"
                );
            }
        }
    }

    #[test]
    fn nothing_that_runs_unattended_leaves_the_fence_whatever_was_declared() {
        let (chat, child) = (session("ses_chat"), session("ses_child"));
        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(PermissionTier::FullUnsandboxed), Some(UNSANDBOXED_AGENT), None);
        for unattended in [&chat, &child] {
            sessions.set_unattended([unattended.clone()]);
            let lineage = [child.clone(), chat.clone()];
            assert_eq!(sessions.may_leave_fence("shell", &lineage), Err(UnfenceRefusal::Automation));
        }
        sessions.set_unattended([]);
        assert_eq!(sessions.may_leave_fence("shell", std::slice::from_ref(&chat)), Ok(()));
    }
}
