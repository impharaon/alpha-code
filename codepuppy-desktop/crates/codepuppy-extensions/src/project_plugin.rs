//! A plugin a project keeps in its own folder, as the package the ledger has of it
//! (`SPEC-opencode-js-runtime-plugins` BR-01, BR-04; its design §4.2, "native sources").
//!
//! Its file stays where it is and is never copied or changed: the package names it, and the engine runs it only
//! while the ledger holds the user's consent to that very file. The consent is for where the code comes from and
//! not for one content of it, so what the project changes in the file later goes by the same answer.

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Value, json};

use crate::admission::{PACKAGE_SCHEMA, canonical_json};
use crate::decoder::Provider;
use crate::package_validator::KERNEL_REVISION;

/// The one entry of such a package.
pub const PLUGIN_ENTRY: &str = "runtime";

/// One file of the plugins of a project.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProjectPlugin {
    file: String,
    /// Where it really lies, in the spelling the engine finds it by.
    source: String,
}

/// The definition of a linked package, with what an install records of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedDefinition {
    pub id: PackageId,
    pub json: String,
    pub digest: Sha256Digest,
}

impl ProjectPlugin {
    /// The file called `file` that really lies at `source`.
    pub fn new(file: impl Into<String>, source: impl Into<String>) -> Self {
        Self { file: file.into(), source: source.into() }
    }

    pub fn file(&self) -> &str {
        &self.file
    }

    /// What the consent to its code is bound to.
    pub fn source(&self) -> &str {
        &self.source
    }

    fn name(&self) -> String {
        let hex = Sha256Digest::hash_bytes(self.source.as_bytes()).to_hex();
        format!("native-{}", hex.get(..32).unwrap_or(&hex))
    }

    /// The package it is in the ledger: one for each place, whatever is in the file. `None` for a place no package
    /// can have.
    pub fn package(&self) -> Option<PackageId> {
        PackageId::new(format!("local:{}", self.name())).ok()
    }

    /// Its definition, as the released client writes it (`packages/ui-mac/src/main/host-code-actions.ts`).
    pub fn definition(&self) -> Option<LinkedDefinition> {
        let binding = Sha256Digest::hash_bytes(self.source.as_bytes()).to_prefixed();
        let definition: Value = json!({
            "schema": PACKAGE_SCHEMA,
            "id": format!("local:{}", self.name()),
            "provider": Provider::Opencode,
            "name": self.name(),
            "presentation": { "displayName": self.file },
            "source": { "kind": "folder", "locator": self.source },
            "entries": [{
                "kind": "opencode-plugin",
                "id": PLUGIN_ENTRY,
                "sourceName": self.file,
                "sourcePath": self.file,
                "target": { "kind": "file", "entry": self.file },
            }],
            "secrets": [],
            "diagnostics": [],
            "ownership": { "authored": "user", "curated": false, "distributed": "third-party", "supportTier": "community" },
            "requires": { "kernelRevision": KERNEL_REVISION },
            "risk": { "hostCode": true },
            "materialization": "link",
            "link": { "bindingId": binding, "topLevel": [{ "kind": "file", "path": self.file, "mode": 0o444 }] },
        });
        let json = canonical_json(&definition);
        Some(LinkedDefinition { id: self.package()?, digest: Sha256Digest::hash_bytes(json.as_bytes()), json })
    }
}
