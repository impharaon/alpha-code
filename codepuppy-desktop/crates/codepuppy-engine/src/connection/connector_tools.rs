//! The tools of the connectors that answer in a folder, as the engine's extension lists them with the rule each
//! goes by (`TOOL_POLICY_RPC` of `packages/schema/src/codepuppy-tool-policy.ts`).

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{CanonicalDirectory, ToolOrigin};
use codepuppy_permissions::tool_policy::ToolPolicyState;
use serde::Deserialize;
use serde_json::{Value, json};

use super::EngineConnectionHandle;
use super::history::{EngineReadError, at, read};
use crate::client::EngineRequest;

/// A tool of a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorTool {
    pub name: String,
    /// The rule it goes by now.
    pub rule: ToolPolicyState,
}

/// What of `ToolPolicyInventoryServiceV1` is read here.
#[derive(Deserialize)]
struct Service {
    source: ToolOrigin,
    origin: String,
    tools: Vec<Tool>,
}

#[derive(Deserialize)]
struct Tool {
    identity: Named,
    effective: Effective,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Effective {
    state: ToolPolicyState,
}

impl EngineConnectionHandle {
    /// The tools of every connector that answers in `directory`, by what the engine calls the connector.
    pub fn connector_tools(
        &self,
        directory: &CanonicalDirectory,
    ) -> Result<BTreeMap<String, Vec<ConnectorTool>>, EngineReadError> {
        let folder = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        let path = ["api", "rpc", "codepuppy.tool-policy", "inventory"];
        let request = at(EngineRequest::post(&path, &json!({ "input": {} })), Some(&folder));
        let services = read(self, &request)?.pointer_mut("/output/services").map(Value::take);
        let services = services.and_then(|services| serde_json::from_value::<Vec<Service>>(services).ok());
        let services = services.ok_or(EngineReadError::Malformed)?;
        let of_connectors = services.into_iter().filter(|service| service.source == ToolOrigin::Mcp);
        let named = |tool: Tool| ConnectorTool { name: tool.identity.name, rule: tool.effective.state };
        Ok(of_connectors.map(|service| (service.origin, service.tools.into_iter().map(named).collect())).collect())
    }
}
