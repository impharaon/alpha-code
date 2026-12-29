//! What Claude Code and Codex keep in folders of their own: skills, and the plugins that are installed there
//! (`detectExternalSources` of `packages/ui-mac/src/main/ecosystem-import.ts`). Which of them count is said here, and
//! what each becomes by the converters of a skill and of a plugin folder the user names themselves.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::conversion::local::{LOCAL_SKILL_FILE, convert_with_fields};
use crate::foreign_import::{ForeignScanSource, plugin_fingerprint};
use crate::sources::{Found, SourcePorts};

/// By this file Codex knows a version of a plugin in its cache.
const CODEX_MANIFEST: &str = ".codex-plugin/plugin.json";
/// Below the folder of Codex, by marketplace, name and version.
const CODEX_CACHE: &str = ".codex/plugins/cache";

/// A folder that lies in another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InnerFolder {
    pub name: String,
    /// Where it really is.
    pub real: PathBuf,
    pub is_link: bool,
    /// When it was written, since 1970.
    pub written: Duration,
}

/// A plugin that is installed in another tool.
struct Listed {
    /// `name@marketplace`, by which it stays the same in every version.
    id: String,
    /// Where it lies, or why nobody can tell.
    folder: Result<PathBuf, UnimportableReason>,
}

impl Listed {
    fn name(&self) -> &str {
        self.id.rsplit_once('@').map_or(&*self.id, |(name, _)| name)
    }
}

/// What was found, and where the plugins lie that can be brought over.
#[derive(Default)]
pub(crate) struct InFolders {
    pub(crate) entries: Vec<ForeignEntry>,
    plugins: Vec<PathBuf>,
}

impl InFolders {
    /// All there is below the folders `root_of` names.
    pub(crate) fn found<'a>(
        source: &dyn ForeignScanSource,
        ports: &dyn SourcePorts,
        root_of: &dyn Fn(PlaceRoot) -> Option<&'a Path>,
    ) -> Self {
        let mut found = Self::default();
        let of = |layout: PlaceLayout| {
            let places = PLACES.iter().filter(move |spec| spec.layout == layout);
            places.filter_map(|spec| Some((spec, root_of(spec.root)?)))
        };
        let (mut names, mut lie) = (BTreeSet::new(), BTreeSet::new());
        for (spec, root) in of(PlaceLayout::Skills) {
            let folder = root.join(spec.relative_path);
            match source.folders(&folder) {
                Ok(inner) => {
                    for one in inner {
                        let Some(outcome) = skill(source, spec, &folder.join(&one.name)) else { continue };
                        // People link one folder into the places of both tools: it is one skill.
                        if names.insert((spec.tool, one.name.clone())) && lie.insert((spec.scope, one.real)) {
                            found.add(spec, &one.name, &folder.join(&one.name), None, outcome);
                        }
                    }
                }
                Err(why) => found.add(spec, "skills", &folder, None, Err(UnimportableReason::Unread(why))),
            }
        }
        for (spec, root) in of(PlaceLayout::Plugins) {
            let list = root.join(spec.relative_path);
            let Some((_, content)) = source.read_file(&list, spec.max_bytes) else { continue };
            let path = list.to_string_lossy().into_owned();
            let file = SourceFile { place: spec.id, relative_path: String::new(), path, content };
            let listed = match spec.tool {
                ForeignTool::ClaudeCode => claude_plugins(source, &file),
                // What keeps this file from being read is said with the servers it has.
                ForeignTool::Codex => Ok(codex_plugins(source, &file, root).unwrap_or_default()),
            };
            match listed {
                Ok(listed) => listed.into_iter().for_each(|one| found.add_plugin(spec, &list, one, ports)),
                Err(why) => found.add(spec, "installed_plugins.json", &list, None, Err(why)),
            }
        }
        found
    }

    /// Whether the file at `path` is one of a plugin that is in the list itself.
    pub(crate) fn has(&self, path: &Path) -> bool {
        self.plugins.iter().any(|folder| path.starts_with(folder))
    }

    /// `locator` tells it from others where that is not by where it lies.
    fn add(
        &mut self,
        spec: &PlaceSpec,
        name: &str,
        path: &Path,
        locator: Option<&str>,
        outcome: Result<Unnamed, UnimportableReason>,
    ) {
        let source_file = path.to_string_lossy().into_owned();
        let kind = spec.kinds.first().copied().unwrap_or(ForeignKind::Skill);
        let identity = ForeignIdentity::of(spec.scope, spec.id, locator.unwrap_or(&source_file), None, kind, name);
        let made = outcome.and_then(|made| made(&identity));
        let (name, outcome) = match made {
            Ok((name, item)) => (name, EntryOutcome::Importable(Box::new(item))),
            Err(why) => (name.to_owned(), EntryOutcome::Unimportable(why)),
        };
        self.entries.push(ForeignEntry {
            identity,
            tool: spec.tool,
            place: spec.id,
            kind,
            install_name: name.clone(),
            name,
            source_file,
            scope: spec.scope,
            outcome,
            existing: ExistingMatch::New,
            conflicts: Vec::new(),
        });
    }

    fn add_plugin(&mut self, spec: &PlaceSpec, list: &Path, listed: Listed, ports: &dyn SourcePorts) {
        let (id, name) = (listed.id.clone(), listed.name().to_owned());
        let place = listed.folder.as_deref().unwrap_or(list).to_owned();
        let made = listed.folder.map(|folder| {
            let name = name.clone();
            Box::new(move |identity: &ForeignIdentity| plugin(identity, &folder, name, ports)) as Unnamed
        });
        self.add(spec, &name, &place, Some(&id), made);
        if matches!(self.entries.last(), Some(ForeignEntry { outcome: EntryOutcome::Importable(_), .. })) {
            self.plugins.push(place);
        }
    }
}

/// What becomes of something once it is known by what it is told from others: its name, and the package.
type Unnamed<'a> = Box<dyn FnOnce(&ForeignIdentity) -> Result<(String, ImportableItem), UnimportableReason> + 'a>;

/// The skill in `folder`; `None` when there is none in it.
fn skill<'a>(
    source: &dyn ForeignScanSource,
    spec: &'static PlaceSpec,
    folder: &Path,
) -> Option<Result<Unnamed<'a>, UnimportableReason>> {
    let file = folder.join(LOCAL_SKILL_FILE);
    let path = file.to_string_lossy().into_owned();
    let (_, content) = source.read_file(&file, spec.max_bytes)?;
    let file = SourceFile { place: spec.id, relative_path: String::new(), path: path.clone(), content };
    let read = read_text(&file).map(drop).and_then(|()| source.read_skill(folder));
    Some(read.map(|files| {
        Box::new(move |identity: &ForeignIdentity| {
            let (plugin, fields) =
                convert_with_fields(&path, files).map_err(|_| UnimportableReason::InvalidFrontmatter)?;
            let name = plugin.definition["entries"][0]["sourceName"].as_str().unwrap_or_default().to_owned();
            if !is_valid_source_name(&name) {
                return Err(UnimportableReason::InvalidField { field: "name" });
            }
            let left = fields
                .into_iter()
                .filter_map(|own| own.becomes.err().map(|kind| UnmappedField { field: own.field, kind }));
            let key = format!("{}:skill:{name}", if spec.scope == ForeignScope::User { "user" } else { "project" });
            let made = ConvertedLocal { plugin, secrets: Vec::new() };
            let item = finalize_entry(made, identity, &name, &key, false, SourceToolFilter::default(), left.collect())?;
            Ok((name, item))
        }) as Unnamed
    }))
}

/// The plugin `name` in `folder`, without its files.
fn plugin(
    identity: &ForeignIdentity,
    folder: &Path,
    name: String,
    ports: &dyn SourcePorts,
) -> Result<(String, ImportableItem), UnimportableReason> {
    let folder = folder.to_string_lossy().into_owned();
    let found = Found::kept_in(&folder, identity.package_id_str(), &name, ports).map_err(UnimportableReason::Source)?;
    let Found::Plugin(found) = found else { return Err(UnimportableReason::Source(SourceRefusal::Nothing)) };
    let ConvertedLocal { plugin, secrets } = found.made;
    let definition = plugin.definition.clone();
    let accepted = plugin.accept().map_err(UnimportableReason::RejectedPackage)?;
    let item = ImportableItem {
        env_references: collect_env_references(&definition["entries"]),
        content_fingerprint: plugin_fingerprint(&definition),
        plugin: ConvertedPlugin { definition, files: BTreeMap::new() },
        secrets,
        unmapped_fields: Vec::new(),
        disabled_in_source: false,
        tool_filter: SourceToolFilter::default(),
        resolved_agent: None,
        runs_itself: RunsItself::of(&accepted.definition),
        folder: Some(folder),
    };
    Ok((name, item))
}

/// Those installed for the user, not for one project. Of several places the first counts at which there is a folder.
fn claude_plugins(source: &dyn ForeignScanSource, file: &SourceFile) -> Result<Vec<Listed>, UnimportableReason> {
    let list = read_json_object(file)?;
    let Some(plugins) = list.get("plugins") else { return Ok(Vec::new()) };
    let plugins = plugins.as_object().ok_or(UnimportableReason::InvalidField { field: "plugins" })?;
    let listed = plugins.iter().filter_map(|(id, installs)| {
        let installs = installs.as_array().map_or(std::slice::from_ref(installs), Vec::as_slice);
        let is_of_user = |one: &&Value| one.is_object() && one.get("scope").is_none_or(|scope| scope == "user");
        let mut installs = installs.iter().filter(is_of_user).peekable();
        installs.peek()?;
        let named = installs.filter_map(|one| one.get("installPath")?.as_str());
        let named: Vec<&Path> = named.map(Path::new).filter(|path| path.is_absolute()).collect();
        let gone = named.first().map_or(UnimportableReason::InvalidField { field: "installPath" }, |path| {
            UnimportableReason::MissingFolder { path: path.to_string_lossy().into_owned() }
        });
        let folder = named.into_iter().find_map(|path| source.real_folder(path)).ok_or(gone);
        Some(Listed { id: id.clone(), folder })
    });
    Ok(listed.collect())
}

/// Those that are switched on, each in the version that was written last.
fn codex_plugins(
    source: &dyn ForeignScanSource,
    file: &SourceFile,
    root: &Path,
) -> Result<Vec<Listed>, UnimportableReason> {
    let is_plain = |name: &str| {
        let is_word = |letter: char| letter.is_alphanumeric() || matches!(letter, '-' | '_' | '.');
        !name.is_empty() && !name.starts_with('.') && name.chars().all(is_word)
    };
    let list = read_toml_table(file)?;
    let plugins = list.get("plugins").and_then(toml::Value::as_table);
    let is_on = |settings: &toml::Value| {
        settings.as_table().is_some_and(|own| own.get("enabled").and_then(toml::Value::as_bool) != Some(false))
    };
    let listed = plugins.into_iter().flatten().filter(|(_, settings)| is_on(settings)).map(|(id, _)| {
        let named = id.rsplit_once('@').filter(|(name, marketplace)| is_plain(name) && is_plain(marketplace));
        let folder = named.ok_or(UnimportableReason::InvalidPath).and_then(|(name, marketplace)| {
            let cache = root.join(CODEX_CACHE).join(marketplace).join(name);
            let versions = source.folders(&cache).map_err(UnimportableReason::Unread)?;
            let has_manifest = |one: &InnerFolder| {
                source.read_file(&cache.join(&one.name).join(CODEX_MANIFEST), MAX_DEFINITION_BYTES).is_some()
            };
            let versions = versions.into_iter().filter(|one| !one.is_link && has_manifest(one));
            let newest = versions.max_by(|one, other| (one.written, &one.name).cmp(&(other.written, &other.name)));
            let gone = || UnimportableReason::MissingFolder { path: cache.to_string_lossy().into_owned() };
            newest.map(|one| one.real).ok_or_else(gone)
        });
        Listed { id: id.clone(), folder }
    });
    Ok(listed.collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
