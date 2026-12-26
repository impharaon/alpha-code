//! The packages this app comes with (`reconcilePreinstalledPackages` of
//! `packages/ui-mac/src/main/first-party-reconcile.ts`). Each is installed once, for all projects, and brought up
//! to date when the app ships a newer one. What the user removed stays removed, what they switched stays switched,
//! and one that cannot be installed keeps none of the others from it.

use codepuppy_extensions::catalog_trust::version_less;
use serde::Deserialize;

use super::*;

/// Names the packages, beside the archives with their files. Both are part of the signed application.
const MANIFEST: &str = "preinstall-seed.json";
const SCHEMA: &str = "codepuppy.preinstall-seed.v1";

#[derive(Deserialize)]
struct Seed {
    schema: String,
    packages: Vec<SeededPackage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeededPackage {
    id: String,
    version: String,
    manifest: Value,
    /// Nothing for a package without files.
    zip_rel_path: Option<String>,
}

impl ExtensionsHost {
    /// Whether this app comes with packages.
    pub fn has_preinstalled(&self) -> bool {
        self.services.preinstalled.is_some()
    }

    /// Installs those of them that are due. Not from a frame: the first time writes all of their files.
    pub fn install_preinstalled(&mut self, at: UtcTimestamp) {
        let Some(folder) = self.services.preinstalled.clone() else { return };
        let Ok(RawReadOutcome::Bytes(seed)) = read_raw(&folder.join(MANIFEST)) else { return };
        let Ok(Seed { schema, packages }) = serde_json::from_slice(&seed) else { return };
        if schema != SCHEMA || matches!(self.ledger, Ledger::Unavailable(_)) {
            return;
        }
        self.not_preinstalled.clear();
        for package in packages {
            if let Err(error) = self.install_seeded(&folder, &package, at) {
                self.not_preinstalled.push((package.id, error));
            }
        }
    }

    /// Those of them that are due and could not be installed at the last start, each with the reason.
    pub fn not_preinstalled(&self) -> &[(String, CustomizationError)] {
        &self.not_preinstalled
    }

    fn install_seeded(
        &mut self,
        folder: &Path,
        package: &SeededPackage,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        let refused = |_| CustomizationError::Refused(InstallRefusal::Unreadable("id"));
        let key = PackageKey { id: PackageId::new(&package.id).map_err(refused)?, scope: InstallScope::Global };
        let held = self.existing()?.map(|db| db.installed_version(&key)).transpose()?.flatten();
        let is_due = match &held {
            Some(version) => version_less(version, &package.version),
            None => !self.is_tombstoned(&key.id)?,
        };
        if !is_due {
            return Ok(());
        }
        let definition = PackageDefinition::read(&package.manifest).map_err(CustomizationError::Refused)?;
        // Code of a newer version is run only once the user agreed to it, on the page.
        if held.is_some() && definition.host_code {
            return Ok(());
        }
        let files = match &package.zip_rel_path {
            Some(path) => match read_raw(&folder.join(path)) {
                Ok(RawReadOutcome::Bytes(zip)) => {
                    read_package_archive(&zip, &definition.tree).map_err(CustomizationError::Archive)?
                }
                Ok(RawReadOutcome::Missing) | Err(_) => return Err(CustomizationError::WrongContent),
            },
            None => Files::new(),
        };
        verify_files(&definition, &files).map_err(CustomizationError::Import)?;
        let order = InstallOrder {
            scope: LedgerScope::Global,
            consent: InstallConsent::Package,
            removals: self.removals.get(&key).copied().unwrap_or_default(),
            account: None,
            answer: InstallAnswer::default(),
        };
        self.install_files(PackageFiles { definition: Arc::new(definition), files, code: None, set: None, order }, at)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../../../tests/unit/preinstalled_packages.rs"]
mod tests;
