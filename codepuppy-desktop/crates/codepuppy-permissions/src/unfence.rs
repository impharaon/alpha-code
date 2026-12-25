//! When one tool call may run outside the fence (ADR-051#sandbox).
//!
//! The user chooses that for a chat, by the agent it works with. The engine's extension asks again for
//! every single call of such a chat, and the host only lets the built-in tools through, only while it
//! knows the chat and only where somebody watches it. Whatever it does not know stays in the fence.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::permissions::PermissionTier;

/// The agent of a chat the user took out of the fence (`UNSANDBOXED_AGENT` of `permission-tier.ts`).
pub const UNSANDBOXED_AGENT: &str = "codepuppy-unsandboxed";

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

/// What the host knows of the sessions of one engine, for as long as that engine runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineSessions {
    /// The chats the user sent a prompt to outside the fence. A choice they take back counts from the
    /// next step on, which the extension sees to; the calls of the step that runs still are its own.
    declared: BTreeSet<SessionId>,
    /// The tier of the last prompt the user sent to each chat.
    tiers: BTreeMap<SessionId, PermissionTier>,
    unattended: BTreeSet<SessionId>,
}

impl EngineSessions {
    /// The user sends a prompt to `session`, for `agent` to work on.
    pub fn prompted(&mut self, session: &SessionId, agent: Option<&str>) {
        if agent == Some(UNSANDBOXED_AGENT) {
            self.declared.insert(session.clone());
        }
        self.tiers.insert(session.clone(), PermissionTier::from_agent_name(agent));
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
        lineage.iter().find_map(|session| self.tiers.get(session)).copied()
    }

    /// Whether one call of `tool` may leave the fence. `lineage` is the session that makes it and the
    /// ones it works for, up to the chat of the user: a subagent goes by the choice for that chat.
    pub fn may_leave_fence(&self, tool: &str, lineage: &[SessionId]) -> Result<(), UnfenceRefusal> {
        if !SESSION_TOOLS.contains(&tool) {
            return Err(UnfenceRefusal::OtherTool);
        }
        if lineage.iter().any(|session| self.unattended.contains(session)) {
            return Err(UnfenceRefusal::Automation);
        }
        let root = lineage.last().ok_or(UnfenceRefusal::UnknownSession)?;
        if self.declared.contains(root) { Ok(()) } else { Err(UnfenceRefusal::Undeclared) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn session(id: &str) -> SessionId {
        SessionId::new(id).unwrap()
    }

    #[test]
    fn only_a_built_in_tool_of_a_chat_the_user_took_out_leaves_the_fence() {
        let (chat, child, other) = (session("ses_chat"), session("ses_child"), session("ses_other"));
        let mut sessions = EngineSessions::default();
        assert_eq!(sessions.may_leave_fence("shell", std::slice::from_ref(&chat)), Err(UnfenceRefusal::Undeclared));
        sessions.prompted(&chat, Some("codepuppy-ask"));
        sessions.prompted(&chat, None);
        assert_eq!(sessions.may_leave_fence("shell", std::slice::from_ref(&chat)), Err(UnfenceRefusal::Undeclared));

        sessions.prompted(&chat, Some(UNSANDBOXED_AGENT));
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

        // The turn that still runs keeps the choice it was started with.
        sessions.prompted(&chat, Some("codepuppy-ask"));
        assert_eq!(sessions.may_leave_fence("write", std::slice::from_ref(&chat)), Ok(()));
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
            sessions.prompted(&chat, agent);
            assert_eq!(sessions.tier(&lineage), Some(tier));
        }
        sessions.set_unattended([chat]);
        assert_eq!(sessions.tier(&lineage), Some(PermissionTier::Auto));
        assert_eq!(sessions.tier(&[]), None);
    }

    #[test]
    fn nothing_that_runs_unattended_leaves_the_fence_whatever_was_declared() {
        let (chat, child) = (session("ses_chat"), session("ses_child"));
        let mut sessions = EngineSessions::default();
        sessions.prompted(&chat, Some(UNSANDBOXED_AGENT));
        for unattended in [&chat, &child] {
            sessions.set_unattended([unattended.clone()]);
            let lineage = [child.clone(), chat.clone()];
            assert_eq!(sessions.may_leave_fence("shell", &lineage), Err(UnfenceRefusal::Automation));
        }
        sessions.set_unattended([]);
        assert_eq!(sessions.may_leave_fence("shell", std::slice::from_ref(&chat)), Ok(()));
    }
}
