//! What is about to be installed, wherever it is from: its definition, where its files are and what of the original is
//! not in it. What came of a source and what the assistant made find their place here among what is there already, by one
//! rule for the page and for the chats (`planConvertedInstall` of `packages/ui-mac/src/main/plugin-sources.ts`).

use std::collections::BTreeMap;
use std::sync::Arc;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Redacted;
use serde_json::{Map, Value};

use crate::catalog_files::{Download, NotPublished};
use crate::catalog_shelf::{CatalogShelf, Offer};
use crate::catalog_trust::CoherentCatalogSet;
use crate::conversion::local::{ConvertedLocal, FieldMatch};
use crate::conversion::{
    AcceptedConversion, ConversionNotice, ConversionRefusal, ConvertedPlugin, files_there, verify_files,
};
use crate::declared::{ONE_CONNECTOR_NEEDED, declare};
use crate::definition::PackageDefinition;
use crate::facts::PackageFacts;
use crate::foreign::ExtractedSecret;
use crate::foreign_import::prepare_foreign_secrets;
use crate::host_code::{CodeTools, HostCodeRefusal, PreparedCode};
use crate::mirrors::DownloadMirrors;
use crate::provenance::InstalledAs;
use crate::settings::SettingRefusal;

/// The files of a package, each by its path in it.
pub type Files = BTreeMap<String, Vec<u8>>;
/// The keys that are saved with it, by the id its definition gives each.
pub type Keys = BTreeMap<String, Redacted<String>>;

/// Where the files of a package come from.
#[derive(Clone)]
pub enum PackageSource {
    Catalog(Offer),
    /// From elsewhere: they are what it was converted to, and these are the keys that stood in it.
    Import(Files, Keys),
}

/// All of a package that is about to be installed.
#[derive(Default)]
pub struct Fetched {
    /// Every file of its definition and no other.
    pub files: Files,
    /// The publication that vouches for them, if any does.
    pub set: Option<Arc<CoherentCatalogSet>>,
    pub code: Option<PreparedCode>,
}

impl Fetched {
    /// A package that is `definition` and runs no code in an engine, with its `files`.
    pub fn of(definition: &PackageDefinition, files: Files) -> Result<Self, ConversionRefusal> {
        verify_files(definition, &files)?;
        Ok(Self { files, ..Self::default() })
    }
}

impl PackageSource {
    /// The keys that stood in it. They are sealed apart from its files, for whoever installs it.
    pub fn keys(&self) -> Keys {
        match self {
            Self::Import(_, keys) => keys.clone(),
            Self::Catalog(_) => Keys::new(),
        }
    }

    /// Fetches `definition` and prepares its code with `tools`. What `read` has of it since before is not fetched again.
    pub fn fetch<E: From<NotPublished> + From<ConversionRefusal> + From<HostCodeRefusal>>(
        self,
        definition: &PackageDefinition,
        read: impl Fn(&str) -> Option<Vec<u8>>,
        download: &Download<'_, E>,
        tools: (Option<&dyn CodeTools>, Option<&DownloadMirrors>),
    ) -> Result<Fetched, E> {
        let (files, set) = match self {
            Self::Import(files, _) => (files, None),
            Self::Catalog(Offer { package, set }) => {
                let files = files_there(definition, read).map_or_else(|| package.files(download), Ok)?;
                (files, Some(set))
            }
        };
        let fetched = Fetched::of(definition, files)?;
        let code = PreparedCode::of(definition, &fetched.files, tools)?;
        Ok(Fetched { set, code, ..fetched })
    }
}

/// A package that is about to be installed.
#[derive(Clone)]
pub struct ToInstall {
    pub definition: Arc<PackageDefinition>,
    /// What the fields of the file it was made of are here, as far as somebody asked.
    pub fields: Vec<FieldMatch>,
    /// What of the original is not here, or not as it was.
    pub notices: Vec<ConversionNotice>,
    pub source: PackageSource,
}

impl From<Offer> for ToInstall {
    fn from(offer: Offer) -> Self {
        let definition = Arc::new(offer.package.definition.clone());
        Self { definition, fields: Vec::new(), notices: Vec::new(), source: PackageSource::Catalog(offer) }
    }
}

impl ToInstall {
    /// A `plugin` that somebody chose as a file, with what became of its `fields`. What one of them says of itself is not
    /// noted a second time.
    pub fn imported(plugin: ConvertedPlugin, fields: Vec<FieldMatch>) -> Result<Self, ConversionRefusal> {
        let mut package = Self::accepted(plugin.accept()?, Keys::new());
        let is_said = |field: &String| fields.iter().any(|own| own.field == *field && own.becomes.is_err());
        package.notices.retain(|notice| !notice.field.as_ref().is_some_and(is_said));
        Ok(Self { fields, ..package })
    }

    /// A `plugin` that is installed in another tool, with the keys that stood in it there.
    pub fn taken_over(plugin: ConvertedPlugin, stood_in_it: &[ExtractedSecret]) -> Result<Self, PlaceRefusal> {
        let keys = prepare_foreign_secrets(stood_in_it)?;
        Ok(Self::accepted(plugin.accept()?, keys))
    }

    fn accepted(AcceptedConversion { definition, notices, files }: AcceptedConversion, keys: Keys) -> Self {
        let source = PackageSource::Import(files, keys);
        Self { definition: Arc::new(definition), fields: Vec::new(), notices, source }
    }
}

/// Why nothing can be installed of what was found or made.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlaceRefusal {
    #[error(transparent)]
    Import(#[from] ConversionRefusal),
    /// A key that stood in it is none that this app takes.
    #[error(transparent)]
    Key(#[from] SettingRefusal),
    #[error("{ONE_CONNECTOR_NEEDED}")]
    NotOneConnector,
}

/// The parts of the package that is installed as this one where something goes, as its definition has them. `None` where
/// there is none.
pub type Parts<'a> = dyn Fn(&PackageId) -> Option<Vec<Value>> + 'a;

/// What is there already where something is about to be installed.
pub struct Here<'a> {
    /// What the catalogue has.
    pub shelf: &'a CatalogShelf,
    /// The packages that are installed from elsewhere, for whichever project.
    pub others: Vec<(&'a PackageId, &'a PackageFacts)>,
    pub parts: Box<Parts<'a>>,
}

impl Here<'_> {
    /// What is installed for `found`, which came of a source: the package of the catalogue that is the same, or it, in the
    /// place of one from elsewhere that is. Its connector needs what is `said` of it, and where nothing is said what the
    /// one before it needs.
    pub fn place(&self, found: ConvertedLocal, said: &Map<String, Value>) -> Result<ToInstall, PlaceRefusal> {
        self.placed(found, said, ConvertedPlugin::accept)
    }

    /// The same for what the assistant `made` for the user.
    pub(crate) fn place_made(
        &self,
        made: ConvertedLocal,
        said: &Map<String, Value>,
    ) -> Result<ToInstall, PlaceRefusal> {
        self.placed(made, said, ConvertedPlugin::accept_own)
    }

    fn placed(
        &self,
        mut one: ConvertedLocal,
        said: &Map<String, Value>,
        accept: fn(ConvertedPlugin) -> Result<AcceptedConversion, ConversionRefusal>,
    ) -> Result<ToInstall, PlaceRefusal> {
        // What its connector may do here tells it from one that may do less.
        let is_said_of_one = declare(&mut one.plugin.definition, said, Vec::new());
        let is_here = |id: &PackageId| (self.parts)(id).is_some();
        let installed_as = InstalledAs::of(&one, self.shelf, self.others.iter().copied(), is_here)?;
        if let InstalledAs::Listed(id) = &installed_as
            && let Some(offer) = self.shelf.offer(id.as_str())
        {
            return Ok(offer.into());
        }
        if !is_said_of_one {
            return Err(PlaceRefusal::NotOneConnector);
        }
        if let InstalledAs::Instead(id) = installed_as {
            one.plugin.definition["id"] = id.as_str().into();
        }
        let before = (self.parts)(&one.plugin.package_id()?).unwrap_or_default();
        declare(&mut one.plugin.definition, said, before);
        let keys = prepare_foreign_secrets(&one.secrets)?;
        Ok(ToInstall::accepted(accept(one.plugin)?, keys))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::conversion::local::FieldUse;
    use crate::conversion::plugin::{self, Node, PluginOrigin, Tree};
    use crate::foreign::UnmappedFieldKind;

    /// The plugin of a folder with these servers.
    fn found(servers: &Value) -> ConvertedLocal {
        let file = |content: Value| Node::File { mode: 0o644, content: content.to_string().into_bytes() };
        let files =
            [(".claude-plugin/plugin.json", json!({ "name": "kit" })), (".mcp.json", json!({ "mcpServers": servers }))];
        let tree = files.into_iter().map(|(path, content)| (path.to_owned(), file(content))).collect::<Tree>();
        let origin = PluginOrigin {
            id: String::from("folder:kit"),
            authored: String::from("/me/kit"),
            source: json!({ "kind": "folder", "locator": "/me/kit" }),
        };
        plugin::convert(&tree, origin, None, &|_| None).unwrap()
    }

    fn said(package: &ToInstall) -> Value {
        serde_json::from_str(&package.definition.json).unwrap()
    }

    #[test]
    fn what_is_found_goes_where_the_same_one_is_and_its_connector_needs_what_was_said_last() {
        let one = found(&json!({ "kit": { "command": "kit-server" } }));
        let mut of_git = one.plugin.definition.clone();
        of_git["source"] = json!({ "kind": "git", "locator": "https://git.example.com/kit" });
        let (id, facts) = (PackageId::new("git:kit").unwrap(), PackageFacts::of(&of_git));
        let mut before = of_git["entries"].as_array().unwrap().clone();
        before[0]["loopbackPorts"] = json!([3000]);
        let (shelf, nothing) = (CatalogShelf::default(), Map::new());
        let parts = |of: &PackageId| (of.as_str() == "git:kit").then(|| before.clone());
        let here = |others| Here { shelf: &shelf, others, parts: Box::new(parts) };
        let ports = |package: &ToInstall| said(package)["entries"][0]["loopbackPorts"].clone();

        let alone = here(Vec::new()).place(one.clone(), &nothing).unwrap();
        assert_eq!((alone.definition.id.as_str(), ports(&alone)), ("folder:kit", Value::Null));
        let instead = here(vec![(&id, &facts)]).place(one.clone(), &nothing).unwrap();
        assert_eq!((instead.definition.id.as_str(), ports(&instead)), ("git:kit", json!([3000])));
        let now = json!({ "loopbackPorts": [9876] }).as_object().unwrap().clone();
        let instead = here(vec![(&id, &facts)]).place(one, &now).unwrap();
        assert_eq!(ports(&instead), json!([9876]));
        assert_eq!(said(&instead)["source"]["kind"], "folder", "it is what was found");

        let two = found(&json!({ "kit": { "command": "kit-server" }, "other": { "command": "other-server" } }));
        assert_eq!(here(Vec::new()).place(two, &now).err(), Some(PlaceRefusal::NotOneConnector));
    }

    #[test]
    fn a_key_that_stood_in_it_is_no_part_of_the_package_and_goes_along() {
        let one =
            found(&json!({ "kit": { "command": "kit-server", "env": { "KIT_API_KEY": "FAKE-key-in-the-folder" } } }));
        let shelf = CatalogShelf::default();
        let here = Here { shelf: &shelf, others: Vec::new(), parts: Box::new(|_| None) };
        let package = here.place(one, &Map::new()).unwrap();
        assert!(!package.definition.json.contains("FAKE-key"));
        let PackageSource::Import(files, keys) = &package.source else { panic!("it is of nobody") };
        assert!(files.values().all(|file| !String::from_utf8_lossy(file).contains("FAKE-key")));
        let keys: Vec<_> = keys.values().map(|key| key.expose_secret().as_str()).collect();
        assert_eq!(keys, ["FAKE-key-in-the-folder"]);
    }

    #[test]
    fn what_a_field_says_of_itself_is_not_noted_twice() {
        let mut plugin = found(&json!({ "kit": { "command": "kit-server" } })).plugin;
        let notice = |more: Value| {
            let mut notice = json!({ "path": "agent.md", "code": "unsupported-setting", "message": "" });
            more.as_object().unwrap().iter().for_each(|(member, value)| notice[member] = value.clone());
            notice
        };
        let notices = [json!({ "field": "tools" }), json!({ "field": "model" }), json!({})].map(notice);
        plugin.definition["diagnostics"] = notices.into_iter().collect();
        let field = |field: &str, becomes| FieldMatch { field: field.to_owned(), becomes };
        let tools = Err(UnmappedFieldKind::UnsupportedCapability);
        let fields = vec![field("tools", tools), field("model", Ok(FieldUse::Model(None)))];
        let package = ToInstall::imported(plugin, fields.clone()).unwrap();
        let noted: Vec<_> = package.notices.iter().map(|notice| notice.field.as_deref()).collect();
        assert_eq!((noted, package.fields), (vec![Some("model"), None], fields));
    }
}
