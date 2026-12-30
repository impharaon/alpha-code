//! What a package is given keys for, and whether that is there still once the key store of the system has answered. The
//! user may take minutes to let it: meanwhile the package may be removed, be another version or have got other keys, and
//! an answer about what was there before changes nothing any more.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::{Map, Value};

use crate::governance::RemovalStamp;
use crate::settings::{Setting, settings};

/// What keys are for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeysFor {
    /// Settings of the package that is there, by the key of each.
    Settings(BTreeSet<String>),
    /// A package that takes the place of the one that is there, and comes with the credentials of these ids.
    Package(BTreeSet<String>),
}

/// An installed package, as far as keys can be for it.
#[derive(Clone, Copy, Debug)]
pub struct Installed<'a> {
    pub version: Sha256Digest,
    pub option_defs: Option<&'a Map<String, Value>>,
    pub secrets: &'a [Value],
    /// What the user set.
    pub options: &'a BTreeMap<String, Value>,
    /// Where each credential is that it has.
    pub refs: &'a BTreeMap<String, String>,
}

/// What stands where keys go. They are given to the package as long as that is what stood there when they were asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stands {
    /// One that was removed and installed again is another one.
    removals: RemovalStamp,
    /// The version that goes with them, if one does.
    replaced: Option<Sha256Digest>,
    places: BTreeMap<String, Place>,
}

/// What is there under one of the names keys are for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    /// How the package keeps it: what was typed is never read as something else.
    setting: Option<Setting>,
    option: Option<Value>,
    /// Where its credential is.
    reference: Option<String>,
}

impl KeysFor {
    /// What stands there now, where the package has been removed as often as `removals` says and `there` is installed.
    pub fn stands(&self, removals: RemovalStamp, there: Option<Installed<'_>>) -> Stands {
        let reference = |id: &str| there?.refs.get(id).cloned();
        let (replaced, places) = match self {
            Self::Package(ids) => {
                let place = |id: &String| Place { setting: None, option: None, reference: reference(id) };
                (there.map(|there| there.version), ids.iter().map(|id| (id.clone(), place(id))).collect())
            }
            Self::Settings(keys) => {
                let offered = there.map_or_else(Vec::new, |there| settings(there.option_defs, there.secrets));
                let asked = offered.into_iter().filter(|setting| keys.contains(&setting.key)).map(|setting| {
                    let place = Place {
                        option: setting.option().and_then(|option| there?.options.get(option)).cloned(),
                        reference: setting.secret().and_then(reference),
                        setting: Some(setting.unworded()),
                    };
                    (setting.key, place)
                });
                (None, asked.collect())
            }
        };
        Stands { removals, replaced, places }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use codepuppy_contracts::entities::{InstallScope, PackageId};
    use serde_json::json;

    use super::*;
    use crate::governance::RemovalTracker;
    use crate::key::PackageKey;

    /// A version of a package with the option `token`, which is `sensitive` or not, `region`, and what the user gave it.
    struct Version {
        definition: Map<String, Value>,
        options: BTreeMap<String, Value>,
        refs: BTreeMap<String, String>,
    }

    impl Version {
        fn new(sensitive: bool, kind: &str) -> Self {
            let option = |of: &str, sensitive: bool| json!({ "type": of, "title": "T", "description": "", "required": false, "sensitive": sensitive });
            let mut token = option("string", sensitive);
            if sensitive {
                token["default"] = json!({ "secret": "key" });
            }
            let definition = json!({ "token": token, "region": option(kind, false) });
            Self {
                definition: definition.as_object().unwrap().clone(),
                options: BTreeMap::from([("region".to_owned(), json!("cn"))]),
                refs: BTreeMap::from([("key".to_owned(), "{file:1/key}".to_owned())]),
            }
        }

        /// What stands of it where `of` goes, after it was removed as `removals` says.
        fn stands(&self, of: &KeysFor, removals: RemovalStamp) -> Stands {
            let secrets = [json!({ "id": "key", "componentId": "$package", "label": "Key", "targets": [] })];
            let version = Sha256Digest::hash_bytes(json!([self.definition]).to_string().as_bytes());
            let there = Installed {
                version,
                option_defs: Some(&self.definition),
                secrets: &secrets,
                options: &self.options,
                refs: &self.refs,
            };
            of.stands(removals, Some(there))
        }
    }

    fn of(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    /// Red before there was a rule: an option that is shown by now took what was typed for the hidden one, and a key
    /// that was saved later was undone by the answer about the one before.
    #[test]
    fn keys_are_for_what_stood_there_as_they_were_asked_for_and_for_nothing_else() {
        let never = RemovalStamp::default();
        let key = PackageKey { id: PackageId::new("package:one").unwrap(), scope: InstallScope::Global };
        let mut tracker = RemovalTracker::default();
        tracker.record_removal(key.clone());
        let removed = tracker.stamp(&key);
        let asked = KeysFor::Settings(of(&["hidden:token"]));
        let before = Version::new(true, "string").stands(&asked, never);

        let mut retitled = Version::new(true, "string");
        retitled.definition["token"]["title"] = json!("Another word for it");
        retitled.options.insert("region".to_owned(), json!("us"));
        assert_eq!(
            retitled.stands(&asked, never),
            before,
            "another version and another setting change nothing about it"
        );

        let mut later = Version::new(true, "string");
        later.refs.insert("key".to_owned(), "{file:2/key}".to_owned());
        for (now, what) in [
            (Version::new(false, "string").stands(&asked, never), "its value is shown by now"),
            (later.stands(&asked, never), "it has got another one"),
            (Version::new(true, "string").stands(&asked, removed), "it was removed and installed again"),
            (asked.stands(never, None), "it is gone"),
        ] {
            assert_ne!(now, before, "{what}");
        }
        let region = KeysFor::Settings(of(&["option:region"]));
        assert_ne!(
            Version::new(true, "number").stands(&region, never),
            Version::new(true, "string").stands(&region, never)
        );
    }

    #[test]
    fn a_package_takes_the_place_only_of_the_one_it_was_asked_for_in_the_place_of() {
        let never = RemovalStamp::default();
        let asked = KeysFor::Package(of(&["key"]));
        let before = Version::new(true, "string").stands(&asked, never);
        assert_eq!(Version::new(true, "string").stands(&asked, never), before);
        let mut later = Version::new(true, "string");
        later.refs.clear();
        assert_ne!(later.stands(&asked, never), before, "its key was taken back");
        assert_ne!(Version::new(false, "string").stands(&asked, never), before, "another version is there by now");
        assert_ne!(asked.stands(never, None), before);
        assert_eq!(asked.stands(never, None), asked.stands(never, None), "nothing was there, and nothing is");
    }
}
