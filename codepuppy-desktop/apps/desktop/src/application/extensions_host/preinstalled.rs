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
            answer: InstallAnswer::default(),
        };
        self.install_files(PackageFiles { definition: Arc::new(definition), files, code: None, set: None, order }, at)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    //! With the very packages the released app comes with (`tests/samples/catalog-v2`).

    use std::fs;

    use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots};
    use codepuppy_contracts::ports::ManualClock;

    use super::*;

    const SHIPPED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/samples/catalog-v2");
    const NOW: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_765_000_000_000);

    /// A data root and the packages of an app, gone with the test.
    struct Desk(PathBuf);

    impl Drop for Desk {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    impl Desk {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("cp-preinstalled-{name}-{}", std::process::id()));
            fs::create_dir_all(folder.join("data")).unwrap();
            Self(folder)
        }

        /// The packages of another version of the app: those of this one, each as `change` leaves it.
        fn ships(&self, change: impl Fn(&mut Value)) -> PathBuf {
            let folder = self.0.join("shipped");
            fs::create_dir_all(folder.join("packages")).unwrap();
            let mut seed: Value = serde_json::from_slice(&fs::read(format!("{SHIPPED}/{MANIFEST}")).unwrap()).unwrap();
            for package in seed["packages"].as_array_mut().unwrap() {
                let zip = package["zipRelPath"].as_str().unwrap().to_owned();
                fs::copy(format!("{SHIPPED}/{zip}"), folder.join(zip)).unwrap();
                change(package);
            }
            fs::write(folder.join(MANIFEST), seed.to_string()).unwrap();
            folder
        }

        /// A start of the app that comes with the packages in `shipped`.
        fn start(&self, shipped: impl Into<PathBuf>) -> ExtensionsHost {
            let root = DataRoot::new(self.0.join("data")).unwrap();
            let layout = DataRootLayout { channel: BuildChannel::Dev, root };
            let composed = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let clock = ManualClock::starting_at(NOW);
            let (ledger, snapshot) = (composed.packages_source().open(), composed.runtime_snapshot);
            let mut host = ExtensionsHost::open(ledger, snapshot, EngineGeneration::new(1), &clock);
            let services =
                CustomizationServices { preinstalled: Some(shipped.into()), ..CustomizationServices::default() };
            host.connect(services, None);
            host.install_preinstalled(NOW);
            host
        }
    }

    /// Every global package with its version, how often it was installed and whether it is on.
    fn installed(host: &ExtensionsHost) -> Vec<(String, String, u64, bool)> {
        let version = |key| host.existing().unwrap().unwrap().installed_version(key).unwrap().unwrap();
        let rows = host.committed.packages.iter();
        rows.map(|row| (row.key.id.as_str().to_owned(), version(&row.key), row.generation, row.enabled)).collect()
    }

    fn key(id: &str) -> PackageKey {
        PackageKey { id: PackageId::new(id).unwrap(), scope: InstallScope::Global }
    }

    #[test]
    fn the_packages_of_the_app_are_there_from_the_first_start_and_installed_once() {
        let desk = Desk::new("first");
        let host = desk.start(SHIPPED);
        assert_eq!(host.not_preinstalled(), []);
        let first = [
            ("package:computer-use", "1.0.1"),
            ("package:core-skills", "1.3.5"),
            ("package:dev-kit", "1.0.2"),
            ("package:office", "1.0.1"),
            ("package:video", "1.0.0"),
        ];
        let first = first.map(|(id, version)| (id.to_owned(), version.to_owned(), 1, true));
        assert_eq!(installed(&host), first);
        assert!(host.committed.packages.iter().all(|row| row.preinstalled));
        let on: Vec<_> = host.launches().into_iter().filter_map(|launch| launch.entry()?.host_name.clone()).collect();
        let connectors = ["computer-use", "word", "excel", "powerpoint", "pdf", "video"];
        assert_eq!(on, connectors.map(|name| format!("codepuppy-{name}")));
        drop(host);
        assert_eq!(installed(&desk.start(SHIPPED)), first);
    }

    #[test]
    fn a_newer_app_brings_its_packages_up_to_date_and_leaves_what_the_user_decided() {
        let desk = Desk::new("newer");
        let mut host = desk.start(SHIPPED);
        host.set_enabled(&key("package:office"), false, NOW).unwrap();
        host.uninstall(&key("package:dev-kit"), NOW).unwrap();
        drop(host);
        let newer = desk.ships(|package| {
            if package["id"] != "package:video" {
                package["version"] = json!("2.0.0");
                package["manifest"]["version"] = json!("2.0.0");
            }
        });
        let host = desk.start(&newer);
        assert_eq!(host.not_preinstalled(), []);
        let mut now = installed(&host);
        now.sort();
        let row = |id: &str, version: &str, times, is_on| (format!("package:{id}"), version.to_owned(), times, is_on);
        let expected = [
            row("computer-use", "2.0.0", 2, true),
            row("core-skills", "2.0.0", 2, true),
            row("office", "2.0.0", 2, false),
            row("video", "1.0.0", 1, true),
        ];
        assert_eq!(now, expected);
        drop(host);
        // An older app on the same data root takes nothing back.
        let mut now = installed(&desk.start(SHIPPED));
        now.sort();
        assert_eq!(now, expected);
    }

    #[test]
    fn a_package_that_cannot_be_installed_keeps_no_other_from_it() {
        let desk = Desk::new("broken");
        let broken = desk.ships(|package| {
            if package["id"] == "package:office" {
                package["zipRelPath"] = json!("packages/not-there.zip");
            }
        });
        let host = desk.start(&broken);
        assert_eq!(host.not_preinstalled(), [("package:office".to_owned(), CustomizationError::WrongContent)]);
        assert_eq!(installed(&host).len(), 4);
        drop(host);
        assert_eq!(installed(&desk.start(SHIPPED)).len(), 5, "the next start tries again");
    }
}
