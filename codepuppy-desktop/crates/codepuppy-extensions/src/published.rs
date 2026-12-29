//! The list of the installed packages as it is published to the engine, read as the engine's own reader does
//! (`buildIndex` of `packages/ext/host/shared/extension-runtime-snapshot-read.ts`, T08).
//!
//! The way down is the engine's: of a list that cannot be read nothing counts, and neither does a package that is no
//! whole record or that is there twice. What is told here besides is which of these it was. "Not installed" is only
//! what a list says that can be read.
//!
//! The folders with the contents of the packages stay as long as somebody goes by them ([`ReadBefore`]): that a package
//! was removed or updated since says nothing about an engine that has read of it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use codepuppy_contracts::entities::EngineGeneration;
use serde_json::{Map, Value, json};

use crate::decoder::{KernelError, KernelErrorCode, decode_package};
use crate::key::{package_folder, part_folder};

/// Why there is no list to go by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NoList {
    /// None was published yet: nothing is installed.
    #[error("no list of installed packages was published")]
    Missing,
    #[error("the list of installed packages cannot be read")]
    Unreadable,
    /// It was read and is none: it is empty, cut off or something else.
    #[error("the list of installed packages is damaged")]
    Damaged,
    /// Another version of this application published it.
    #[error("the list of installed packages is of another version")]
    OtherVersion,
}

/// What a list says that can be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PublishedList {
    pub packages: Vec<PublishedPackage>,
    /// Those that count for nothing.
    pub refused: Vec<RefusedPackage>,
    folders: Vec<String>,
}

/// A package on the list that counts.
#[derive(Clone, Debug, PartialEq)]
pub struct PublishedPackage {
    /// The name of its folder ([`package_folder`]).
    pub key: String,
    record: Value,
}

/// One part of such a package.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PublishedPart<'a> {
    /// The part as the definition of the package has it.
    pub entry: &'a Value,
    /// It is switched on and not quarantined.
    pub is_live: bool,
}

/// A package on the list that counts for nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedPackage {
    /// As the list calls it, where it does.
    pub id: Option<String>,
    pub why: Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It is no whole record of an installed package.
    Malformed,
    /// Several claim to be this package, or it names one skill file twice: nobody can say which holds.
    Contested,
}

impl PublishedList {
    /// Reads the content of the file.
    pub fn read(bytes: &[u8]) -> Result<Self, NoList> {
        let list: Value = serde_json::from_slice(bytes).map_err(|_| NoList::Damaged)?;
        match list.get("v").and_then(Value::as_u64) {
            Some(1) => {}
            Some(_) => return Err(NoList::OtherVersion),
            None => return Err(NoList::Damaged),
        }
        let of = |name: &str| list.get(name).and_then(Value::as_array).ok_or(NoList::Damaged);
        let (packages, folders) = (of("packages")?, of("enabledSkillDirs")?);
        of("projectTrust")?;
        let revision = list.get("revision").and_then(Value::as_u64);
        revision.filter(|revision| *revision <= MAX_SAFE_INTEGER).ok_or(NoList::Damaged)?;

        let refused = |record: &Value, why| {
            let id = record.get("packageId").and_then(Value::as_str).map(str::to_owned);
            RefusedPackage { id, why }
        };
        let (whole, partial): (Vec<_>, Vec<_>) = packages.iter().partition(|record| is_whole(record));
        let whole = whole.into_iter().map(|record| PublishedPackage { key: key_of(record), record: record.clone() });
        let whole: Vec<_> = whole.collect();
        let mut claims: HashMap<String, usize> = HashMap::new();
        for package in &whole {
            *claims.entry(package.key.clone()).or_default() += 1;
        }
        let (packages, contested): (Vec<_>, Vec<_>) =
            whole.into_iter().partition(|package| claims.get(&package.key) == Some(&1) && package.is_of_one_mind());
        let partial = partial.into_iter().map(|record| refused(record, Refused::Malformed));
        let contested = contested.iter().map(|package| refused(&package.record, Refused::Contested));
        let refused = partial.chain(contested).collect();

        let is_scoped = |folder: &&Value| {
            folder
                .get("scope")
                .is_some_and(|scope| scope == "global" || scope.get("scopeKey").is_some_and(Value::is_string))
        };
        let folders = folders.iter().filter(is_scoped).filter_map(|folder| folder.get("dir")?.as_str());
        Ok(Self { packages, refused, folders: folders.map(str::to_owned).collect() })
    }

    /// The folder of every skill that is installed, switched on and not quarantined.
    pub fn skill_folders(&self) -> BTreeSet<String> {
        let of = |package: &PublishedPackage| {
            let skills = package.live("skill").map(|entry| part_folder(string_at(entry, "/id")));
            skills.map(|skill| (package.key.clone(), skill)).collect::<Vec<_>>()
        };
        let installed: BTreeSet<_> = self.packages.iter().flat_map(of).collect();
        let is_installed = |folder: &&String| {
            let name = |path: &Path| path.file_name().and_then(|name| name.to_str()).map(str::to_owned);
            let folder = Path::new(folder.as_str());
            folder.parent().and_then(name).zip(name(folder)).is_some_and(|named| installed.contains(&named))
        };
        self.folders.iter().filter(is_installed).cloned().collect()
    }
}

impl PublishedPackage {
    pub fn id(&self) -> &str {
        string_at(&self.record, "/packageId")
    }

    pub fn provider(&self) -> &str {
        string_at(&self.record, "/provider")
    }

    /// The folder of the project it is installed for; `None` for one that is for everybody.
    pub fn project(&self) -> Option<&str> {
        self.record.pointer("/scope/projectPath").and_then(Value::as_str)
    }

    /// Where its files are.
    pub fn root(&self) -> &Path {
        Path::new(string_at(&self.record, "/packageRoot"))
    }

    pub fn parts(&self) -> impl Iterator<Item = PublishedPart<'_>> {
        let is = |item: &Value, field: &str| item.get(field) == Some(&Value::Bool(true));
        let items = self.record.get("entries").and_then(Value::as_array).into_iter().flatten();
        items.filter_map(move |item| {
            Some(PublishedPart { entry: item.get("entry")?, is_live: is(item, "enabled") && !is(item, "tripped") })
        })
    }

    /// Its parts of this kind that are switched on and not quarantined, each as its definition has it.
    pub fn live<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Value> {
        let live = self.parts().filter(|part| part.is_live).map(|part| part.entry);
        live.filter(move |entry| string_at(entry, "/kind") == kind)
    }

    /// Whether every live skill has a file of its own.
    fn is_of_one_mind(&self) -> bool {
        let mut files = BTreeSet::new();
        self.live("skill").all(|skill| files.insert(string_at(skill, "/sourcePath")))
    }
}

/// The names of folders with the contents of packages; `None` where nobody can say which, and then it may be any.
pub type Contents = Option<BTreeSet<String>>;

/// The folders `list`, the content of the file, names, whether or not the package counts that names them: the files of
/// each package and the code of its own that an engine loads.
pub fn contents_of(list: &[u8]) -> Contents {
    let list: Value = serde_json::from_slice(list).ok()?;
    let packages = list.get("packages")?.as_array()?;
    let folders = packages.iter().flat_map(|package| {
        let parts = package.get("entries").and_then(Value::as_array).into_iter().flatten();
        parts.map(|part| string_at(part, "/hostCode/runtimeRoot")).chain([string_at(package, "/packageRoot")])
    });
    Some(folders.filter_map(|folder| Some(Path::new(folder).file_name()?.to_str()?.to_owned())).collect())
}

/// What engines may still have open of lists that another took the place of. An engine takes each newer one, and yet goes
/// on by the one before with what it has begun until it ends: the process of a connector, the code of a plugin, a skill
/// that a chat was told of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadBefore {
    /// Each folder such a list named, with the last engine that was there when it was replaced.
    contents: BTreeMap<String, EngineGeneration>,
    /// The last engine that was there when one was replaced that nobody could read.
    unread: Option<EngineGeneration>,
}

impl ReadBefore {
    /// Another list took the place of the one that named `contents`, and `engines` were there by then. Each engine has a
    /// higher number than those that began before it.
    pub fn replaced(&mut self, contents: Contents, engines: &[EngineGeneration]) {
        self.contents.retain(|_, last| is_one_there(engines, *last));
        self.unread = self.unread.filter(|last| is_one_there(engines, *last));
        let Some(last) = engines.iter().max() else { return };
        match contents {
            Some(contents) => self.contents.extend(contents.into_iter().map(|folder| (folder, *last))),
            None => self.unread = Some(*last),
        }
    }

    /// What of it stays for `engines`, which are there now.
    pub fn held_by(&self, engines: &[EngineGeneration]) -> Contents {
        if self.unread.is_some_and(|last| is_one_there(engines, last)) {
            return None;
        }
        let held = self.contents.iter().filter(|(_, last)| is_one_there(engines, **last));
        Some(held.map(|(folder, _)| folder.clone()).collect())
    }
}

/// Whether one of `engines` began no later than `last`.
fn is_one_there(engines: &[EngineGeneration], last: EngineGeneration) -> bool {
    engines.iter().any(|engine| *engine <= last)
}

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The text at `at`; nothing of a package that [`is_whole`] is read as empty when it is not.
fn string_at<'a>(of: &'a Value, at: &str) -> &'a str {
    of.pointer(at).and_then(Value::as_str).unwrap_or_default()
}

fn key_of(record: &Value) -> String {
    package_folder(record.pointer("/scope/scopeKey").and_then(Value::as_str), string_at(record, "/packageId"))
}

/// Whether `package` is a whole record of an installed package (`validPackage` of the same reader).
fn is_whole(package: &Value) -> bool {
    let texts = |of: &Value, names: &[&str]| names.iter().all(|name| of.get(name).is_some_and(Value::is_string));
    let record = |name: &str| package.get(name).and_then(Value::as_object);
    let list = |name: &str| package.get(name).and_then(Value::as_array);
    // What may be absent; `null` is not.
    let maybe = |name: &str, valid: &dyn Fn(&Map<String, Value>) -> bool| match package.get(name) {
        None => true,
        Some(value) => value.as_object().is_some_and(valid),
    };
    let reference = |value: &Value| {
        let file = value.as_str().and_then(|value| value.strip_prefix("{file:")?.strip_suffix('}'));
        file.is_some_and(|file| !file.is_empty() && !file.contains('}'))
    };
    let (Some(entries), Some(grants), Some(host_code)) =
        (list("entries"), list("grants"), package.get("hostCode").and_then(Value::as_bool))
    else {
        return false;
    };
    let switches =
        |item: &Value| ["enabled", "tripped"].iter().all(|name| item.get(name).is_some_and(Value::is_boolean));
    let entry = |item: &Value| switches(item) && item.get("hostName").is_none_or(Value::is_string);
    let scope = package.get("scope");
    texts(package, &["packageId", "name", "provider", "packageRoot", "pluginData", "manifestDigest"])
        && scope.is_some_and(|scope| scope == "global" || texts(scope, &["scopeKey", "projectPath"]))
        && entries.iter().all(entry)
        && entries_have_a_known_shape(entries)
        && list("secrets").is_some()
        && record("options").is_some()
        && record("secretRefs").is_some_and(|references| references.values().all(reference))
        && grants.iter().all(Value::is_string)
        && (!host_code || grants.iter().any(|grant| grant == "host-code"))
        && maybe("mcpVersions", &|versions| versions.values().all(Value::is_string))
        && maybe("defaults", &|defaults| defaults.get("agent").is_none_or(Value::is_string))
        && maybe("executables", &|files| {
            files.iter().all(|(name, path)| is_executable_name(name) && path.as_str().is_some_and(is_below_a_package))
        })
}

/// Whether the package grammar knows the shape of every entry. What the grammar says of a whole
/// definition is not asked: the list carries its entries only.
fn entries_have_a_known_shape(entries: &[Value]) -> bool {
    let definitions = entries.iter().map(|item| item.get("entry").cloned().unwrap_or_default());
    let of_an_entry = |error: &KernelError| {
        error.path.strip_prefix("/entries/").is_some_and(|place| match error.code {
            KernelErrorCode::UnknownField => true,
            KernelErrorCode::Schema => !place.contains('/'),
            _ => false,
        })
    };
    let judged = decode_package(&json!({ "entries": definitions.collect::<Vec<_>>() }));
    judged.err().is_none_or(|errors| !errors.iter().any(of_an_entry))
}

/// `pluginExecutableName` of the kernel.
fn is_executable_name(name: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    name.len() <= 63 && name.starts_with(|first: char| first.is_ascii_lowercase()) && name.bytes().all(plain)
}

/// `pluginRelativePath` of the kernel.
fn is_below_a_package(path: &str) -> bool {
    let drive = path.as_bytes().get(1) == Some(&b':') && path.starts_with(|first: char| first.is_ascii_alphabetic());
    !drive && !path.contains(['\0', '\\']) && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::tests::corpus::published;

    fn folders(names: &[&str]) -> Contents {
        Some(names.iter().map(|name| (*name).to_owned()).collect())
    }

    fn engines<const N: usize>(numbers: [u64; N]) -> [EngineGeneration; N] {
        numbers.map(EngineGeneration::new)
    }

    /// Two engines, the second of which began after a package was updated: what each has read of stays until it has ended,
    /// whatever was published since.
    #[test]
    fn what_an_engine_read_of_a_list_before_stays_until_it_has_ended() {
        let mut read = ReadBefore::default();
        assert_eq!(read.held_by(&engines([1])), folders(&[]));
        read.replaced(folders(&["notes-1", "code-1"]), &engines([1]));
        assert_eq!(read.held_by(&engines([1])), folders(&["code-1", "notes-1"]));
        assert_eq!(read.held_by(&engines([2])), folders(&[]), "it began with the list that is there");
        assert_eq!(read.held_by(&[]), folders(&[]));

        read.replaced(folders(&["notes-2", "code-1"]), &engines([1, 2]));
        assert_eq!(read.held_by(&engines([1, 2])), folders(&["code-1", "notes-1", "notes-2"]));
        assert_eq!(read.held_by(&engines([2, 3])), folders(&["code-1", "notes-2"]), "the first has ended");
        assert_eq!(read.held_by(&engines([3])), folders(&[]));
        // One that is still ending goes by no number any more: it may be the first there was.
        assert_eq!(read.held_by(&engines([0, 3])), folders(&["code-1", "notes-1", "notes-2"]));

        read.replaced(folders(&["notes-3"]), &engines([3]));
        assert_eq!(
            read.held_by(&engines([0, 3])),
            folders(&["notes-3"]),
            "nobody was there any more that had the others"
        );
        read.replaced(folders(&["notes-4"]), &[]);
        assert_eq!(read, ReadBefore::default(), "nobody has read that one");
    }

    /// What nobody can say does not mean that there is nothing.
    #[test]
    fn a_list_nobody_could_read_when_it_was_replaced_may_have_named_anything() {
        let mut read = ReadBefore::default();
        read.replaced(folders(&["notes-1"]), &engines([1]));
        read.replaced(None, &engines([1, 2]));
        read.replaced(folders(&["notes-2"]), &engines([2, 3]));
        assert_eq!((read.held_by(&engines([2, 3])), read.held_by(&engines([1]))), (None, None));
        assert_eq!(read.held_by(&engines([3])), folders(&["notes-2"]), "that one began after it");
        assert_eq!(read.held_by(&[]), folders(&[]));

        let every_part = published()["lists"][2]["list"].clone();
        assert_eq!(contents_of(every_part.to_string().as_bytes()).map(|named| named.len()), Some(1), "{every_part}");
        assert_eq!(contents_of(br#"{"v":1,"packages":[]}"#), folders(&[]));
        for no_list in ["", "{", "[]", "{\"v\":1}", "{\"v\":1,\"packages\":{}}"] {
            assert_eq!(contents_of(no_list.as_bytes()), None, "{no_list}");
        }
    }

    #[test]
    fn a_published_list_is_read_as_the_engine_reads_it() {
        let samples = published();
        let lists = samples["lists"].as_array().unwrap();
        assert_eq!(lists.len(), 22);
        for sample in lists {
            let bytes = sample["text"].as_str().map_or_else(|| sample["list"].to_string(), str::to_owned);
            let read = PublishedList::read(bytes.as_bytes());
            let name = &sample["name"];
            if sample.get("fails").is_some() {
                let why = if sample["desktop"] == "other-version" { NoList::OtherVersion } else { NoList::Damaged };
                assert_eq!(read, Err(why), "{name}");
                continue;
            }
            let read = read.unwrap();
            let expected = &sample["read"];
            let keys: Vec<_> = read.packages.iter().map(|package| package.key.as_str()).collect();
            assert_eq!(json!(keys), expected["packages"], "{name}");
            let folders = read.skill_folders();
            let folders: Vec<_> = folders.iter().map(|dir| dir.strip_prefix("/engine/skills/").unwrap()).collect();
            assert_eq!(json!(folders), expected["skills"], "{name}");
            let refused = read.refused.iter().map(|package| {
                let code = match package.why {
                    Refused::Malformed => "package_invalid",
                    Refused::Contested => "duplicate_identity",
                };
                json!({ "code": code, "packageId": package.id })
            });
            assert_eq!(json!(refused.collect::<Vec<_>>()), expected["refused"], "{name}");
        }
    }
}
