//! The rules of the tools, as the engine's extension keeps them for a folder
//! (`TOOL_POLICY_RPC` of `packages/schema/src/codepuppy-tool-policy.ts`, `packages/ext/src/policy/rpc.ts`).
//!
//! The extension puts one change after the other: it reads the document, changes one rule and has this desktop
//! write it. Changes of several windows are therefore sent as they are, and none undoes another.

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_permissions::tool_inventory::ToolInventory;
use codepuppy_permissions::tool_policy::{ToolPolicyRecord, ToolPolicySelector};
use serde_json::{Value, json};

use super::EngineConnectionHandle;
use super::history::{at, await_plugins};
use crate::client::{EngineRequest, ExchangeFailure};
use crate::session_shapes::text;

/// Which rules are meant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToolRulesOf {
    /// Those of the project the folder is in; outside of one those of every place.
    #[default]
    Folder,
    /// Those that count wherever a project has none of its own.
    Everywhere,
}

/// Why nothing was read, or a change was not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ToolRulesError {
    #[error("the engine is still starting")]
    Starting,
    #[error("the engine has no tool rules")]
    NotWired,
    #[error("the document of the tool rules is damaged and has to be reset first")]
    Quarantined,
    #[error("the engine does not take this rule")]
    InvalidRule,
    #[error("the document of the tool rules could not be written")]
    NotWritten,
    #[error("the engine gave no answer")]
    NoAnswer,
    #[error("the engine's answer was not understood")]
    Malformed,
}

impl From<ExchangeFailure> for ToolRulesError {
    fn from(_: ExchangeFailure) -> Self {
        Self::NoAnswer
    }
}

/// What the extension said against a call, by the table of the released client (`rpcFailure` of
/// `packages/ui-mac/src/main/tool-policy-client.ts`).
fn refusal(status: u16, body: Option<&Value>) -> ToolRulesError {
    match (status, body.and_then(|body| text(body, "type"))) {
        (503, _) => ToolRulesError::Starting,
        (400, Some("rpc.unavailable")) => ToolRulesError::NotWired,
        (400, Some("quarantined")) => ToolRulesError::Quarantined,
        (400, Some("invalid-record" | "rpc.invalid_input")) => ToolRulesError::InvalidRule,
        (500, _) | (400, Some("write-failed")) => ToolRulesError::NotWritten,
        _ => ToolRulesError::NoAnswer,
    }
}

/// `input` for the rules `of`: the extension takes a bare one for those of the folder.
fn scoped(mut input: Value, of: ToolRulesOf) -> Value {
    if of == ToolRulesOf::Everywhere {
        input["scope"] = json!("user");
    }
    input
}

impl EngineConnectionHandle {
    /// Calls `method` in `directory`, or in the engine's own folder, once. One that is still opening the folder
    /// did not hear the call, and is asked again when it has its plugins.
    fn tool_rules(
        &self,
        method: &str,
        directory: Option<&CanonicalDirectory>,
        input: Value,
    ) -> Result<Value, ToolRulesError> {
        let directory = directory.or_else(|| self.default_directory());
        let folder = directory.map(|directory| self.directories().to_engine(directory)).transpose();
        let folder = folder.map_err(|_| ToolRulesError::NoAnswer)?;
        let request = EngineRequest::post(&["api", "rpc", "codepuppy.tool-policy", method], &json!({ "input": input }));
        let request = at(request, folder.as_deref());
        let call = || {
            let answer = self.send(&request)?;
            let body: Option<Value> = answer.json();
            if !answer.is_success() {
                return Err(refusal(answer.status, body.as_ref()));
            }
            Ok(body.and_then(|mut body| body.get_mut("output").map(Value::take)).unwrap_or_default())
        };
        match call() {
            Err(ToolRulesError::NotWired) => {
                await_plugins(self, folder.as_deref()).ok();
                call()
            }
            said => said,
        }
    }

    /// Every tool there is for `directory`, with the rule it goes by.
    pub fn tool_inventory(
        &self,
        directory: Option<&CanonicalDirectory>,
        of: ToolRulesOf,
    ) -> Result<ToolInventory, ToolRulesError> {
        let read = self.tool_rules("inventory", directory, scoped(json!({}), of))?;
        serde_json::from_value(read).map_err(|_| ToolRulesError::Malformed)
    }

    /// Has the user's choice `rule` take the place of the one about the same tools. It counts from the next call
    /// of a tool on, of a turn that runs too.
    pub fn set_tool_rule(
        &self,
        directory: Option<&CanonicalDirectory>,
        of: ToolRulesOf,
        rule: &ToolPolicyRecord,
    ) -> Result<(), ToolRulesError> {
        self.tool_rules("setRecord", directory, scoped(json!({ "record": rule }), of)).map(drop)
    }

    /// Takes the user's choice about `selector` back: what is above it counts again.
    pub fn remove_tool_rule(
        &self,
        directory: Option<&CanonicalDirectory>,
        of: ToolRulesOf,
        selector: &ToolPolicySelector,
    ) -> Result<(), ToolRulesError> {
        self.tool_rules("removeRecord", directory, scoped(json!({ "selector": selector }), of)).map(drop)
    }

    /// Puts the document aside, where it stays, and begins with none. Returns the workspace whose rules those
    /// were.
    pub fn reset_tool_rules(
        &self,
        directory: Option<&CanonicalDirectory>,
        of: ToolRulesOf,
    ) -> Result<String, ToolRulesError> {
        let done = self.tool_rules("reset", directory, scoped(json!({}), of))?;
        text(&done, "workspace").map(str::to_owned).ok_or(ToolRulesError::Malformed)
    }
}

#[cfg(test)]
mod tests;
