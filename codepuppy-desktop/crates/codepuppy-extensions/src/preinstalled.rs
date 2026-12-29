//! The packages an app comes with, as the list beside their archives names them, and which of them are due: as the app
//! has them, and as the catalog has them later.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;

use crate::catalog_trust::version_less;
use crate::definition::PackageDefinition;
use crate::known::Unread;

const SCHEMA: &str = "codepuppy.preinstall-seed.v1";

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
    pub fn is_due(&self, held: Option<&str>, is_removed: bool) -> bool {
        held.map_or(!is_removed, |held| version_less(held, &self.version))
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
    }
}
