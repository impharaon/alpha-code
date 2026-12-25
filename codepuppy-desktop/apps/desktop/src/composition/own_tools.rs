//! The tools that are the application's own: what its installation lists of the extension and of its connectors, and
//! what its cloud offers. A call is shown as one of them only when it is on these lists, whatever it says of itself
//! (ADR-041 decision 5). They say nothing of what is asked about or allowed, which the extension's gate decides.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use codepuppy_cloud::FirstPartyCloudTool;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_session::{OwnTools, TrustedBindingSet};
use codepuppy_storage::read_raw;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::managed_engine::EngineInstall;

/// Lists the extension's own tools, beside it (`packages/ext/scripts/build.ts`).
const EXTENSION_TOOLS: &str = "bundled-tools.json";

#[derive(Default, Deserialize)]
struct Extension {
    tools: BTreeSet<String>,
}

/// The connectors of the installation, each with what it offers (`packages/ext/scripts/gen-office-mcp-tools.ts`).
#[derive(Default, Deserialize)]
struct Connectors {
    formats: BTreeMap<String, Connector>,
}

#[derive(Deserialize)]
struct Connector {
    tools: Vec<Tool>,
}

#[derive(Deserialize)]
struct Tool {
    name: String,
}

/// The own tools of the application that runs the engine of `install`. A list that is not there names none.
pub fn own_tools(install: &EngineInstall) -> TrustedBindingSet {
    let extension: Extension =
        install.ext_plugin.as_ref().map(|ext| listed(&ext.join(EXTENSION_TOOLS))).unwrap_or_default();
    let connectors: Connectors = listed(&install.office_manifest);
    let offered = connectors.formats.into_values().flat_map(|connector| connector.tools);
    TrustedBindingSet::of(OwnTools {
        of_the_cloud: FirstPartyCloudTool::ALL.map(|tool| tool.tool_name().to_owned()).into(),
        of_the_extension: extension.tools,
        of_connectors: offered.map(|tool| tool.name).collect(),
    })
}

fn listed<T: Default + DeserializeOwned>(file: &Path) -> T {
    let Ok(RawReadOutcome::Bytes(bytes)) = read_raw(file) else { return T::default() };
    serde_json::from_slice(&bytes).unwrap_or_default()
}
