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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_contracts::ports::ClockPort;
    use codepuppy_contracts::primitives::Sha256Digest;
    use codepuppy_platform::SystemClock;
    use codepuppy_session::tool_display::TrustedAuthorityKind;

    use super::*;
    use crate::application::system::SystemPorts;

    /// Which of the calls the extension vouches for `own` are shown as the application's.
    fn shown(own: &TrustedBindingSet) -> [bool; 4] {
        use TrustedAuthorityKind::{Bundled, Cloud};
        let evidence = Sha256Digest::hash_bytes(b"the files of some version");
        [
            (ToolOrigin::Plugin, "plugin:%2Fan%2Folder%2Fversion:codepuppy_echo", Bundled, "plugin:codepuppy-ext"),
            (ToolOrigin::Mcp, "mcp:word:read_docx", Bundled, "mcp:word"),
            (ToolOrigin::Plugin, "plugin:codepuppy-cloud:cloud_web_search", Cloud, "native:codepuppy-cloud"),
            (ToolOrigin::Plugin, "plugin:%2Fan%2Folder%2Fversion:tidy", Bundled, "plugin:codepuppy-ext"),
        ]
        .map(|(origin, tool, kind, binding)| {
            own.verifies(origin, &CanonicalToolId::new(tool).unwrap(), kind, binding, &evidence)
        })
    }

    /// The application takes the lists from the installation it starts its engines from. What is on none of them is
    /// not its own, whoever vouches for it, and without the lists only the cloud's are.
    #[test]
    fn the_own_tools_are_those_the_installation_lists_and_those_of_the_cloud() {
        let root = std::env::temp_dir().join(format!("cp-own-tools-{}", std::process::id()));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.clone()).unwrap() };
        let layout = codepuppy_storage::resolve_data_layout(&layout).unwrap();
        let clock: Arc<dyn ClockPort> = Arc::new(SystemClock::default());
        let install = EngineInstall::of_this_application(&layout);
        assert_eq!(shown(&own_tools(&install)), [false, false, true, false]);

        let write = |file: &Path, bytes: &[u8]| {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        };
        // As `packages/ext/scripts/build.ts` writes it.
        let extension = r#"{
  "moduleSha256": "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d",
  "tools": ["cloud_web_search", "codepuppy_echo"],
  "readable": { "cloud_web_search": "Search the web", "codepuppy_echo": "Echo" }
}
"#;
        write(&install.ext_plugin.as_ref().unwrap().join(EXTENSION_TOOLS), extension.as_bytes());
        // A real one (`packages/ext/test-fixtures/office-mcp/PROVENANCE.txt`).
        let connectors = include_bytes!("../../../../../packages/ext/test-fixtures/office-mcp/tools.json");
        write(&install.office_manifest, connectors);
        assert_eq!(shown(&SystemPorts::of_this_computer(&layout, &clock).own_tools), [true, true, true, false]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
