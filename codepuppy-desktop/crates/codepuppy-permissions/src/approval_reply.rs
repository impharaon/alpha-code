//! The engine's approval replies (design §6.7 `ApprovalReplyPort`) and which answers a card may
//! offer. `codepuppy-engine` implements the port; the composition root injects it. A persistent
//! decision is saved by this domain first, so the port only ever carries `once` or a rejection.

use codepuppy_contracts::entities::ApprovalRequestId;
use codepuppy_contracts::primitives::{EpochFence, MutationFailure, UtcTimestamp};

use crate::DomainError;
use crate::egress_documents::{EgressSite, EgressSiteKind};
use crate::fingerprint::{ApprovalAction, ApprovalFacts};
use crate::rules::{SavedAt, persistable_rules_for_call};

/// The engine's approval replies. A persistent scope never reaches the engine as `always`.
pub trait ApprovalReplyPort: Send + Sync {
    fn reply_once(&self, request: &ApprovalRequestId, fence: &EpochFence) -> Result<(), MutationFailure<DomainError>>;
    fn reply_reject(&self, request: &ApprovalRequestId, fence: &EpochFence)
    -> Result<(), MutationFailure<DomainError>>;
}

/// Whether "always" can be remembered for these facts: a shell command saved as its exact command
/// line, a directory write saved as its folder, or a held connection saved as its site. Anything else
/// is never widened to a whole tool, so the card does not offer it.
pub fn can_remember(facts: &ApprovalFacts) -> bool {
    if let ApprovalAction::NetworkTunnel { destination } = &facts.action {
        return EgressSite::new(EgressSiteKind::Host, destination.host()).is_ok();
    }
    facts.target_identity.is_some()
        || persistable_rules_for_call(facts, SavedAt::from_utc(UtcTimestamp::from_epoch_millis(0))).is_ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::fingerprint::ApprovalAction;
    use crate::tests::support::{facts, mcp_facts, target, write_facts};

    #[test]
    fn only_an_exact_command_line_or_a_directory_write_can_be_remembered() {
        let shell = facts(ApprovalAction::Shell { program: String::from("git status") }, &["git", "status"]);
        assert!(can_remember(&shell), "a shell command is saved as its exact command line");
        assert!(can_remember(&write_facts(target("src", "/work/repo/src", 1, 2))), "saved as its folder");
        assert!(!can_remember(&facts(ApprovalAction::Read, &["src/main.rs"])), "never widened to the whole tool");
        assert!(!can_remember(&mcp_facts(3)), "a connector tool is never remembered as a whole");
        let empty = facts(ApprovalAction::Shell { program: String::from("  ") }, &[]);
        assert!(!can_remember(&empty), "no command line, nothing to save");
        let tunnel = |host| {
            let destination = crate::egress_cua::EgressDestination::new(host, 443).unwrap();
            facts(ApprovalAction::NetworkTunnel { destination }, &[])
        };
        assert!(can_remember(&tunnel("example.com")), "saved as its site");
        assert!(!can_remember(&tunnel("2606:4700::1111")), "the sites document has no spelling for it");
    }
}
