//! The packages this app comes with (`reconcilePreinstalledPackages` of
//! `packages/ui-mac/src/main/first-party-reconcile.ts`). Each is installed once, for all projects, and brought up
//! to date when the app ships a newer one. What the user removed stays removed, what they switched stays switched,
//! and one that cannot be installed keeps none of the others from it.

use codepuppy_extensions::preinstalled::{SeededPackage, seeded};

use super::*;

/// Names the packages, beside the archives with their files. Both are part of the signed application.
const MANIFEST: &str = "preinstall-seed.json";

impl ExtensionsHost {
    /// Whether this app comes with packages.
    pub fn has_preinstalled(&self) -> bool {
        self.services.preinstalled.is_some()
    }

    /// Installs those of them that are due. Not from a frame: the first time writes all of their files.
    pub fn install_preinstalled(&mut self, at: UtcTimestamp) {
        let folder = self.services.preinstalled.clone().filter(|_| !self.is_unreadable());
        let Some(folder) = folder else { return };
        let packages = match read_raw(&folder.join(MANIFEST)) {
            Ok(RawReadOutcome::Bytes(list)) => seeded(&list),
            Ok(RawReadOutcome::Missing) | Err(_) => Err(Unread),
        };
        let mut fails =
            |package: SeededPackage| self.install_seeded(&folder, &package, at).err().map(|error| (package.id, error));
        let failed = packages.map(|packages| packages.into_iter().filter_map(&mut fails).collect());
        self.not_preinstalled.take(failed, Vec::new);
    }

    /// Those of them that are due and could not be installed at the last start, each with the reason.
    pub fn not_preinstalled(&self) -> &[(String, CustomizationError)] {
        self.not_preinstalled.get()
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
        if !package.is_due(held.as_deref(), self.is_tombstoned(&key.id)?) {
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
            removals: self.removals.stamp(&key),
            account: None,
            answer: InstallAnswer::default(),
        };
        let package =
            PackageFiles { definition: Arc::new(definition), files, code: None, set: None, keys: Keys::new(), order };
        self.install_files(package, at).map(drop)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../../../../tests/unit/preinstalled_packages.rs"]
mod tests;
