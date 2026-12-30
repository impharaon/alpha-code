//! What this application itself goes by of the list it writes for the engine: which package is which and where it counts,
//! what its connectors are started from, and which of its parts are for what. Nobody works that out a second time.

use std::path::Path;

use codepuppy_contracts::entities::{CanonicalDirectory, InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_extensions::change::ConnectorTurn;
use codepuppy_extensions::connection::{AuthorizationRequest, ConnectorOf};
use codepuppy_extensions::definition::{ConnectorDefinition, cloud_entries, connector_definitions};
use codepuppy_extensions::key::{PackageKey, counts_in};
use serde_json::{Value, json};

use super::{ExtensionRuntimeSnapshotV1, RuntimeEntry, RuntimePackage, RuntimeScope};

impl ExtensionRuntimeSnapshotV1 {
    /// The installed package `key`.
    pub fn package(&self, key: &PackageKey) -> Option<&RuntimePackage> {
        let mut named = self.packages.iter().filter(|package| package.package_id == key.id.as_str());
        named.find(|package| package.key().is_some_and(|own| own.scope == key.scope))
    }
}

impl RuntimePackage {
    /// What the ledger knows it by.
    pub fn key(&self) -> Option<PackageKey> {
        let scope = match &self.scope {
            RuntimeScope::Global => InstallScope::Global,
            RuntimeScope::Project { scope_key, .. } => {
                InstallScope::Project { project_id: ProjectId::new(scope_key.clone()).ok()? }
            }
        };
        Some(PackageKey { id: PackageId::new(self.package_id.clone()).ok()?, scope })
    }

    /// The project it is installed for; `None` for all of them.
    pub fn project(&self) -> Option<CanonicalDirectory> {
        match &self.scope {
            RuntimeScope::Global => None,
            RuntimeScope::Project { project_path, .. } => CanonicalDirectory::new(project_path.as_str()).ok(),
        }
    }

    /// Its connectors that are neither switched off nor quarantined.
    pub fn connectors(&self) -> Vec<ConnectorDefinition> {
        self.connectors_among(RuntimeEntry::live)
    }

    /// Those of its connectors whose part `is_meant`.
    pub fn connectors_among(&self, is_meant: impl Fn(&RuntimeEntry) -> bool) -> Vec<ConnectorDefinition> {
        let entries = self.entries.iter().filter(|entry| is_meant(entry)).map(|entry| entry.entry.clone());
        connector_definitions(&entries.collect::<Vec<_>>(), &self.secrets)
    }

    /// What of it runs in the cloud, as its definition has it.
    pub fn in_cloud(&self) -> Vec<Value> {
        cloud_entries(self.entries.iter().map(|entry| &entry.entry)).cloned().collect()
    }

    /// The part `connector` is.
    pub fn entry_of(&self, connector: &ConnectorDefinition) -> Option<&RuntimeEntry> {
        self.entries.iter().find(|entry| entry.id() == Some(&connector.entry_id))
    }

    /// Stands for all that `entry`, a connector of it, is started from, and for the name it is started under: what was
    /// begun or heard of it under another is about that one. A credential that was replaced is in another file.
    pub fn setup_of(&self, entry: &RuntimeEntry) -> Sha256Digest {
        let RuntimeEntry { entry, host_name, .. } = entry;
        let set = json!([self.package_root, host_name, entry, self.options, self.secret_refs, self.mcp_versions]);
        Sha256Digest::hash_bytes(set.to_string().as_bytes())
    }

    /// Its `connector` as whoever runs it is told that it is on.
    pub fn turned_on(&self, connector: &ConnectorDefinition) -> Option<ConnectorTurn> {
        let entry = self.entry_of(connector)?;
        Some(ConnectorTurn {
            name: entry.host_name.clone()?,
            project: self.project(),
            setup: self.setup_of(entry),
            is_on: true,
        })
    }

    /// What is asked of the user's account with its `connector`. `None` for one nobody signs in to.
    pub fn account(&self, connector: &ConnectorDefinition) -> Option<AuthorizationRequest> {
        Some(AuthorizationRequest {
            of: ConnectorOf::in_package(&self.key()?, connector)?,
            name: self.entry_of(connector)?.host_name.clone()?,
            project: self.project(),
            connector: connector.name.clone(),
        })
    }

    /// Whether it has a language service for the file at `path` of `project`. That goes by the ending of the name, as the
    /// engine's own choice of a service does.
    pub fn speaks(&self, project: &CanonicalDirectory, path: &str) -> bool {
        let Some(ending) = Path::new(path).extension().map(|ending| format!(".{}", ending.to_string_lossy())) else {
            return false;
        };
        let mut services = self.entries.iter().filter(|entry| entry.live() && entry.entry["kind"] == "lsp");
        counts_in(self.project().as_ref(), project)
            && services.any(|entry| entry.entry["server"]["extensionToLanguage"].get(&ending).is_some())
    }
}

impl RuntimeEntry {
    /// What its definition calls it by.
    pub fn id(&self) -> Option<&str> {
        self.text("id")
    }

    /// Stands for the code an engine that starts now loads as this part.
    pub fn code(&self) -> Option<Sha256Digest> {
        Some(Sha256Digest::hash_bytes(&serde_json::to_vec(self.host_code.as_ref()?).ok()?))
    }
}
