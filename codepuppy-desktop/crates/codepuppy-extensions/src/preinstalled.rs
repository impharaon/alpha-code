//! The packages an app comes with, as the list beside their archives names them, and which of them are due: as the app
//! has them, and as the catalog has them later.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::PackageId;
use serde::Deserialize;
use serde_json::Value;

use crate::admission::InstallRefusal;
use crate::archive::read_package_archive;
use crate::catalog_files::NotPublished;
use crate::catalog_trust::version_less;
use crate::definition::PackageDefinition;
use crate::known::Unread;
use crate::to_install::Files;

const SCHEMA: &str = "codepuppy.preinstall-seed.v1";

/// The packages of the list (`packages/ext/resources/catalog-v2/preinstall-seed.json`).
const OWN: [&str; 5] =
    ["package:computer-use", "package:core-skills", "package:dev-kit", "package:office", "package:video"];

/// Whether the package `id` is one the app comes with. Installing one marks its row as the list does, wherever it was
/// fetched, so removing it leaves the tombstone.
pub fn is_own(id: &PackageId) -> bool {
    OWN.contains(&id.as_str())
}

#[derive(Deserialize)]
struct Seed {
    schema: String,
    packages: Vec<SeededPackage>,
}

/// A package the app comes with.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeededPackage {
    pub id: String,
    pub version: String,
    pub manifest: Value,
    /// Nothing for a package without files.
    pub zip_rel_path: Option<String>,
}

/// The packages `list` names. It is a part of the app: one that says nothing to go by is damaged, which is not that the
/// app comes with none.
pub fn seeded(list: &[u8]) -> Result<Vec<SeededPackage>, Unread> {
    let Seed { schema, packages } = serde_json::from_slice(list).map_err(|_| Unread)?;
    if schema == SCHEMA { Ok(packages) } else { Err(Unread) }
}

impl SeededPackage {
    /// Whether it is to be installed: over an older version that is `held`, or where there is none and the user did not
    /// remove it (`is_removed`).
    fn is_due(&self, held: Option<&str>, is_removed: bool) -> bool {
        held.map_or(!is_removed, |held| version_less(held, &self.version))
    }

    /// Its definition, where it is due. Code of a newer version is run only once the user agreed to it, on the page.
    pub fn due(&self, held: Option<&str>, is_removed: bool) -> Result<Option<PackageDefinition>, InstallRefusal> {
        if !self.is_due(held, is_removed) {
            return Ok(None);
        }
        let definition = PackageDefinition::read(&self.manifest)?;
        Ok((held.is_none() || !definition.host_code).then_some(definition))
    }

    /// Its files as `definition` lists them, from the archive that `read` finds beside the list.
    pub fn files(
        &self,
        definition: &PackageDefinition,
        read: impl Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<Files, NotPublished> {
        let Some(path) = &self.zip_rel_path else { return Ok(Files::new()) };
        let zip = read(path).ok_or(NotPublished::WrongContent)?;
        read_package_archive(&zip, &definition.tree).map_err(NotPublished::Archive)
    }
}

/// Whether the version `offered` of a package the app came with takes the place of the one that is there without the
/// user being asked: it is one of our own, has no code that runs inside the engine, and asks for no key but the `given`
/// ones (`reconcileRemoteFirstPartyUpdates` of `packages/ui-mac/src/main/first-party-reconcile.ts`). Any other waits on
/// its page until they press for it.
pub(crate) fn asks_nothing(offered: &PackageDefinition, given: &BTreeSet<&str>) -> bool {
    let Ok(stated) = serde_json::from_str::<Value>(&offered.json) else { return false };
    let is = |pointer: &str, word: &str| stated.pointer(pointer).and_then(Value::as_str) == Some(word);
    let is_ours = is("/ownership/distributed", "codepuppy") && is("/ownership/supportTier", "first-party");
    let is_given = |key: &Value| key.get("id").and_then(Value::as_str).is_some_and(|id| given.contains(id));
    let mut keys = stated.get("secrets").and_then(Value::as_array).into_iter().flatten();
    is_ours && !offered.host_code && keys.all(is_given)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The list of the released app.
    const LIST: &str = include_str!("../../../tests/samples/catalog-v2/preinstall-seed.json");

    #[test]
    fn a_list_that_says_nothing_to_go_by_does_not_say_that_there_are_none() {
        let named: Vec<String> = seeded(LIST.as_bytes()).unwrap().into_iter().map(|package| package.id).collect();
        assert_eq!(
            named.join(" "),
            "package:computer-use package:core-skills package:dev-kit package:office package:video"
        );
        let is_own = |id: &str| is_own(&PackageId::new(id).unwrap());
        assert!(named.iter().all(|id| is_own(id)) && !is_own("package:research"));
        let of_another_kind = LIST.replacen(SCHEMA, "codepuppy.preinstall-seed.v2", 1);
        for damaged in ["", &LIST[..LIST.len() / 2], r#"{"schema":"codepuppy.preinstall-seed.v1"}"#, &of_another_kind] {
            assert_eq!(seeded(damaged.as_bytes()), Err(Unread), "{damaged:.60}");
        }
        assert_eq!(seeded(br#"{"schema":"codepuppy.preinstall-seed.v1","packages":[]}"#), Ok(Vec::new()));
    }

    /// The packages alpha-web published.
    const PUBLISHED: &str = include_str!("../../../tests/samples/catalog-v2/snapshot.json");

    #[test]
    fn a_version_the_catalog_has_comes_by_itself_only_where_it_asks_the_user_nothing() {
        let published: Value = serde_json::from_str(PUBLISHED).unwrap();
        let listed = published["channels"]["stable"]["payload"]["body"].as_str().unwrap();
        let listed: Value = serde_json::from_str(listed).unwrap();
        let manifest = |id: &str| {
            let mut packages = listed["packages"].as_array().unwrap().iter();
            packages.find(|package| package["id"] == id).unwrap()["manifest"].clone()
        };
        let comes = |manifest: &Value, given: &[&str]| {
            asks_nothing(&PackageDefinition::read(manifest).unwrap(), &given.iter().copied().collect())
        };
        let research = manifest("package:research");
        assert!(comes(&manifest("package:office"), &[]) && comes(&research, &[]));
        assert!(!comes(&manifest("mcp:playwright"), &[]), "somebody else wrote it");
        let mut of_others = research.clone();
        of_others["ownership"]["distributed"] = Value::from("third-party");
        assert!(!comes(&of_others, &[]), "nor is it ours because it says so of its support alone");

        let (github, key) = (manifest("package:github"), "GITHUB_PERSONAL_ACCESS_TOKEN");
        assert_eq!([&[][..], &["OTHER"], &["OTHER", key]].map(|given| comes(&github, given)), [false, false, true]);
        let mut with_code = PackageDefinition::read(&research).unwrap();
        with_code.host_code = true;
        assert!(!asks_nothing(&with_code, &BTreeSet::new()));
    }

    #[test]
    fn one_is_due_over_an_older_version_and_where_the_user_did_not_remove_it() {
        let office =
            seeded(LIST.as_bytes()).unwrap().into_iter().find(|package| package.id == "package:office").unwrap();
        assert_eq!(office.version, "1.0.1");
        let due = [(None, false), (None, true), (Some("1.0.0"), false), (Some("1.0.1"), false), (Some("1.1.0"), false)]
            .map(|(held, is_removed)| office.is_due(held, is_removed));
        assert_eq!(due, [true, false, true, false, false]);

        // Code that is there already is not replaced before the user agreed to the new one.
        let converted: Value = serde_json::from_str(include_str!("../testdata/converted-plugins.json")).unwrap();
        let with_code = converted["samples"]["opencode"]["definition"].as_str().unwrap();
        let manifest = serde_json::from_slice(&crate::encoding::decode_base64(with_code).unwrap()).unwrap();
        let with_code = SeededPackage { manifest, ..office.clone() };
        let comes = |package: &SeededPackage| {
            [None, Some("1.0.0"), Some("1.0.1")].map(|held| package.due(held, false).unwrap().is_some())
        };
        assert_eq!((comes(&office), comes(&with_code)), ([true, true, false], [true, false, false]));
    }

    #[test]
    fn its_files_are_those_of_the_archive_beside_the_list() {
        const KIT: &[u8] = include_bytes!(
            "../../../tests/samples/catalog-v2/packages/package.dev-kit-d7fc23731ae5b15f137a8b6edafb2962a3eb51b925c6dc094e3af39f560c6447.zip"
        );
        let mut packages = seeded(LIST.as_bytes()).unwrap().into_iter();
        let kit = packages.find(|package| package.id == "package:dev-kit").unwrap();
        let definition = kit.due(None, false).unwrap().unwrap();
        let named = format!("packages/package.dev-kit-{}.zip", crate::sha256::sha256(KIT).to_hex());
        let files = kit.files(&definition, |path| (path == named).then(|| KIT.to_vec())).unwrap();
        assert!(!files.is_empty() && crate::conversion::verify_files(&definition, &files).is_ok());
        assert_eq!(kit.files(&definition, |_| None), Err(NotPublished::WrongContent), "a part of the app is gone");
        let without = SeededPackage { zip_rel_path: None, ..kit };
        assert_eq!(without.files(&definition, |_| None), Ok(Files::new()));
    }
}
