//! Shared fixtures for the policy, fingerprint and directory tests.

use codepuppy_contracts::entities::{CanonicalDirectory, CanonicalToolId, ToolOrigin};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::directory_fence::{DirectoryTargetIdentity, DirectoryTargets};
use crate::fingerprint::{ApprovalAction, ApprovalFacts};

pub(crate) const WORKSPACE: &str = "/work/repo";

pub(crate) fn tool(id: &str) -> CanonicalToolId {
    CanonicalToolId::new(id).unwrap()
}

pub(crate) fn dir(path: &str) -> CanonicalDirectory {
    CanonicalDirectory::new(path).unwrap()
}

pub(crate) fn digest(byte: u8) -> Sha256Digest {
    Sha256Digest::from_bytes([byte; 32])
}

/// A builtin tool call inside the workspace.
pub(crate) fn facts(action: ApprovalAction, resources: &[&str]) -> ApprovalFacts {
    ApprovalFacts {
        canonical_tool_id: tool("builtin::read"),
        origin: ToolOrigin::Builtin,
        namespace: None,
        action,
        normalized_resources: resources.iter().map(|resource| (*resource).to_owned()).collect(),
        binding_evidence_digest: None,
        workspace_directory: Some(dir(WORKSPACE)),
        target_identity: None,
    }
}

/// An MCP connector tool bound to the service definition with digest `binding`.
pub(crate) fn mcp_facts(binding: u8) -> ApprovalFacts {
    ApprovalFacts {
        canonical_tool_id: tool("mcp::github::create_issue"),
        origin: ToolOrigin::Mcp,
        namespace: Some(String::from("github")),
        action: ApprovalAction::Tool,
        normalized_resources: Vec::new(),
        binding_evidence_digest: Some(digest(binding)),
        workspace_directory: Some(dir(WORKSPACE)),
        target_identity: None,
    }
}

pub(crate) fn target(requested: &str, canonical: &str, device_id: u64, inode_id: u64) -> DirectoryTargetIdentity {
    DirectoryTargetIdentity {
        requested_path: requested.to_owned(),
        canonical_dir: dir(canonical),
        device_id,
        inode_id,
        is_there: true,
        is_protected_subpath: false,
    }
}

/// A file write whose directory target is `target`.
pub(crate) fn write_facts(target: DirectoryTargetIdentity) -> ApprovalFacts {
    writes_facts(vec![target])
}

/// A write of one file in each of `targets`.
pub(crate) fn writes_facts(targets: Vec<DirectoryTargetIdentity>) -> ApprovalFacts {
    ApprovalFacts {
        canonical_tool_id: tool("builtin::write"),
        action: ApprovalAction::Write,
        normalized_resources: targets
            .iter()
            .map(|target| format!("{}/new.txt", target.canonical_dir.as_str()))
            .collect(),
        target_identity: DirectoryTargets::new(targets),
        ..facts(ApprovalAction::Write, &[])
    }
}
