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
        let services = CustomizationServices { preinstalled: Some(shipped.into()), ..CustomizationServices::default() };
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
    // The next start of the same app brings the removed one no more than a newer app does.
    let decided = desk.start(SHIPPED);
    assert_eq!(decided.not_preinstalled(), []);
    let is_on = |id: &str| installed(&decided).iter().find(|row| row.0 == id).map(|row| row.3);
    assert_eq!(["package:dev-kit", "package:office", "package:video"].map(is_on), [None, Some(false), Some(true)]);
    drop(decided);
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

/// The page of the one package that works with it says whether the document runtime of the app is there.
#[test]
fn the_office_package_alone_needs_the_document_runtime_of_the_app() {
    let desk = Desk::new("documents");
    let mut host = desk.start(SHIPPED);
    for is_there in [None, Some(true), Some(false)] {
        host.connect(
            CustomizationServices { has_document_runtime: is_there, ..CustomizationServices::default() },
            None,
        );
        assert_eq!(host.view().has_document_runtime, is_there);
    }
    let view = host.view();
    let need_it = view.packages.iter().filter(|row| row.package.facts.needs_document_runtime);
    assert_eq!(need_it.map(|row| row.package.key.id.as_str()).collect::<Vec<_>>(), ["package:office"]);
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

/// The list is a part of the app. One that is gone, was written half or is of another kind does not say that the app
/// comes with nothing: the page says that it could not be read, and it is read again.
#[test]
fn an_app_whose_list_of_packages_cannot_be_read_does_not_come_with_none() {
    let of_another_kind = r#"{"schema":"codepuppy.preinstall-seed.v0","packages":[]}"#;
    for (name, damage) in [("gone", None), ("half", Some(r#"{"schema":"#)), ("other", Some(of_another_kind))] {
        let desk = Desk::new(&format!("unread-{name}"));
        let shipped = desk.ships(|_| {});
        let list = shipped.join(MANIFEST);
        let whole = fs::read(&list).unwrap();
        match damage {
            None => fs::remove_file(&list).unwrap(),
            Some(text) => fs::write(&list, text).unwrap(),
        }
        let mut host = desk.start(&shipped);
        let seen = |host: &ExtensionsHost| (installed(host).len(), host.view().is_unsure);
        assert_eq!(seen(&host), (0, true), "{name}");
        host.read_again(NOW);
        assert_eq!(seen(&host), (0, true), "{name}: it is as it was");
        fs::write(&list, whole).unwrap();
        host.read_again(NOW);
        assert_eq!(seen(&host), (5, false), "{name}");
    }
}
