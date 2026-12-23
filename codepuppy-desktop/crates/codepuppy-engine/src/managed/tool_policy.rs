//! The user's tool settings, written for the extension of an engine: it reads them in the engine's data
//! folder and cannot write there from inside its fence.

use std::io::ErrorKind;
use std::path::Path;

use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_permissions::tool_policy::tool_policy_document;
use codepuppy_storage::{WriteHardening, read_raw, write_durable};

use crate::sidecar_wire::{ToolPolicyWriteReply, ToolPolicyWriteRequest};

/// Does what `request` asks in `folder`, whole or not at all: whatever goes wrong, the document there was
/// is the one that counts.
pub fn write_tool_policy(
    folder: &Path,
    request: &ToolPolicyWriteRequest,
    now: UtcTimestamp,
    hardening: &dyn WriteHardening,
) -> ToolPolicyWriteReply {
    match request {
        ToolPolicyWriteRequest::Malformed => ToolPolicyWriteReply::failed("malformed tool policy write request"),
        ToolPolicyWriteRequest::Save { partition, records } => {
            let bytes = match tool_policy_document(partition, records) {
                Ok(bytes) => bytes,
                Err(refused) => return ToolPolicyWriteReply::failed(refused.to_string()),
            };
            let path = folder.join(partition.file_name());
            let is_there = || matches!(read_raw(&path), Ok(RawReadOutcome::Bytes(found)) if found == bytes);
            match write_durable(&path, &bytes, Confidentiality::Ordinary, hardening) {
                Ok(_) => ToolPolicyWriteReply::written(None),
                // It may be there all the same: what the engine reads next decides.
                Err(MutationFailure::Ambiguous { .. }) if is_there() => ToolPolicyWriteReply::written(None),
                Err(_) => ToolPolicyWriteReply::failed("the tool settings could not be written"),
            }
        }
        ToolPolicyWriteRequest::Reset { partition } => {
            let path = folder.join(partition.file_name());
            let mut aside = path.clone().into_os_string();
            aside.push(format!(".quarantined-{}", now.epoch_millis()));
            match std::fs::rename(&path, &aside) {
                Ok(()) => ToolPolicyWriteReply::written(aside.into_string().ok()),
                Err(error) if error.kind() == ErrorKind::NotFound => ToolPolicyWriteReply::written(None),
                Err(_) => ToolPolicyWriteReply::failed("the tool settings could not be put aside"),
            }
        }
    }
}
