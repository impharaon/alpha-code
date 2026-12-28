//! The four permission tiers of an interactive chat (execution-permissions EP-08). A tier travels
//! with each message as the engine agent the message names, so the engine freezes it per step and a
//! chat's tier is read back from its last user message: there is no file of tiers.
//!
//! The names and the table are those of `packages/ext/host/shared/permission-tier.ts`, which the
//! packaged engine's policy gate reads.

use serde::{Deserialize, Serialize};

/// Engine agent of [`PermissionTier::ReadOnly`].
pub const READONLY_AGENT: &str = "codepuppy-readonly";
/// Engine agent of [`PermissionTier::Ask`].
pub const ASK_AGENT: &str = "codepuppy-ask";
/// Engine agent of [`PermissionTier::Auto`], when explicitly named (`build`).
pub const AUTO_AGENT: &str = "build";
/// Engine agent of [`PermissionTier::FullUnsandboxed`].
pub const UNSANDBOXED_AGENT: &str = "codepuppy-unsandboxed";

/// How much an interactive chat may do without asking. The wire names are the `PermMode` values of
/// the desktop baseline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionTier {
    /// 只读: reads, and refuses to change anything.
    #[serde(rename = "readonly")]
    ReadOnly,
    /// 请求审批: asks before it changes anything.
    #[serde(rename = "ask")]
    Ask,
    /// 自动: acts inside the sandbox without asking.
    #[default]
    #[serde(rename = "allow")]
    Auto,
    /// 全部批准（无沙盒）: acts without asking, its built-in tools outside the sandbox.
    #[serde(rename = "unsandboxed")]
    FullUnsandboxed,
}

impl PermissionTier {
    /// Every tier, from the one that may do least, in the order a selector lists them.
    pub const ALL: [PermissionTier; 4] = [Self::ReadOnly, Self::Ask, Self::Auto, Self::FullUnsandboxed];

    /// The engine agent a message of this tier names. `None` names none: the engine's own build
    /// agent, or the one the user picked, answers inside the sandbox.
    pub const fn agent_name(self) -> Option<&'static str> {
        match self {
            Self::ReadOnly => Some(READONLY_AGENT),
            Self::Ask => Some(ASK_AGENT),
            Self::Auto => None,
            Self::FullUnsandboxed => Some(UNSANDBOXED_AGENT),
        }
    }

    /// The tier an agent's name itself stands for (`codepuppy-readonly`, `codepuppy-ask`,
    /// `build`, `codepuppy-unsandboxed`). `None` for any other agent name (an extension's,
    /// a command's, a subagent's, or empty), which carries no tier of its own.
    pub fn named_by_agent(agent: &str) -> Option<Self> {
        match agent {
            READONLY_AGENT => Some(Self::ReadOnly),
            ASK_AGENT => Some(Self::Ask),
            AUTO_AGENT => Some(Self::Auto),
            UNSANDBOXED_AGENT => Some(Self::FullUnsandboxed),
            _ => None,
        }
    }

    /// The tier of a chat whose last user message named `agent`. An agent that is no tier's own
    /// (`build`, or one the user picked) runs as [`PermissionTier::Auto`].
    pub fn from_agent_name(agent: Option<&str>) -> Self {
        agent.and_then(Self::named_by_agent).unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The producer of the agent names, read from the source the packaged engine is built from.
    const BASELINE: &str = include_str!("../../../../packages/ext/host/shared/permission-tier.ts");

    #[test]
    fn a_chat_gets_its_tier_back_from_the_agent_of_its_last_message() {
        for tier in PermissionTier::ALL {
            assert_eq!(PermissionTier::from_agent_name(tier.agent_name()), tier);
        }
        for agent in [None, Some("build"), Some("reviewer"), Some(""), Some("readonly"), Some("CODEPUPPY-ASK")] {
            assert_eq!(PermissionTier::from_agent_name(agent), PermissionTier::Auto, "{agent:?}");
        }
        assert_eq!(PermissionTier::default(), PermissionTier::Auto);
    }

    #[test]
    fn tiers_carry_the_names_the_engine_policy_reads() {
        let wire: Vec<String> = PermissionTier::ALL.iter().map(|tier| serde_json::to_string(tier).unwrap()).collect();
        assert_eq!(wire, ["\"readonly\"", "\"ask\"", "\"allow\"", "\"unsandboxed\""]);
        for (tier, constant) in [
            (PermissionTier::ReadOnly, "READONLY_AGENT"),
            (PermissionTier::Ask, "ASK_AGENT"),
            (PermissionTier::FullUnsandboxed, "UNSANDBOXED_AGENT"),
        ] {
            let agent = tier.agent_name().unwrap();
            assert!(BASELINE.contains(&format!("export const {constant} = \"{agent}\"")), "{constant} is not {agent}");
            let mode = serde_json::to_string(&tier).unwrap();
            assert!(BASELINE.contains(&format!("{}: {constant},", mode.trim_matches('"'))), "{mode} is not {constant}");
        }
        assert!(BASELINE.contains("allow: null,"));
    }
}
