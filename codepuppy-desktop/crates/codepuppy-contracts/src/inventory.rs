//! Services bundled with the desktop and verified at packaging and startup (T00, T23).

use serde::{Deserialize, Serialize};

/// Closed inventory of bundled runtime services.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BundledService {
    /// Video understanding MCP server.
    VideoMcp,
    /// Office document runtime.
    OfficeRuntime,
    /// Computer-use driver.
    CuaDriver,
    /// Local application connectors.
    AppConnectors,
    /// Container connectors over the Docker Engine API.
    ContainerConnectors,
}

impl BundledService {
    pub const ALL: [BundledService; 5] = [
        BundledService::VideoMcp,
        BundledService::OfficeRuntime,
        BundledService::CuaDriver,
        BundledService::AppConnectors,
        BundledService::ContainerConnectors,
    ];
}
