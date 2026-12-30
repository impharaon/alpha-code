//! What an installer reads from a `PluginPackageV2` definition before admission judges it: the
//! identity and texts a page shows, the files it installs, and what each connector needs.
//!
//! A definition that breaks the kernel's grammar is refused here already, so nobody is shown, or
//! asked to agree to, a package another consumer cannot read. Whether this host installs it is
//! [`crate::admission::admit`]'s answer, over the same canonical JSON this module carries unchanged.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{ContentDigest, PackageId};
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::Value;

use crate::admission::{self, InstallRefusal, LedgerEntryKind};
use crate::local_app::NeededApp;
use crate::package_validator::{ArchiveEntry, ArchiveNode, package_content_digest};

/// One component a definition declares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefinitionEntry {
    pub id: String,
    pub kind: LedgerEntryKind,
    pub name: String,
}

/// The texts a page shows for a package, in one language.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageText {
    pub name: String,
    pub description: String,
}

/// The texts of a package in every language it has them in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageTexts {
    own: PackageText,
    localized: BTreeMap<String, PackageText>,
}

impl PackageTexts {
    /// Those of the definition `value`; `None` for one without a name.
    pub fn of(value: &Value) -> Option<Self> {
        let name = string(value, "name")?;
        let presentation = value.get("presentation");
        let own = PackageText {
            name: presentation.and_then(|shown| string(shown, "displayName")).unwrap_or(name),
            description: string(value, "description").unwrap_or_default(),
        };
        let localized = presentation
            .and_then(|shown| shown.get("locales"))
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(language, shown)| {
                let text = PackageText {
                    name: string(shown, "displayName").unwrap_or_else(|| own.name.clone()),
                    description: string(shown, "description").unwrap_or_else(|| own.description.clone()),
                };
                (language.clone(), text)
            })
            .collect();
        Some(Self { own, localized })
    }

    /// The texts in `language` (`zh`, `en`), or the package's own when it has no translation.
    pub fn text(&self, language: &str) -> &PackageText {
        self.localized.get(language).unwrap_or(&self.own)
    }
}

/// The commands no published package may have in place of the application's own (`acceptedCatalogPackage` of
/// `packages/ui-mac/src/main/packages-store/catalog.ts`).
pub(crate) const OWN_COMMANDS: [&str; 3] = ["init", "review", "customize-opencode"];

/// A package definition as an installer reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageDefinition {
    pub id: PackageId,
    pub version: String,
    /// The definition's canonical JSON and its SHA-256: what an install records and what a consent
    /// is given for.
    pub json: String,
    pub digest: Sha256Digest,
    pub content: ContentDigest,
    pub tree: Vec<ArchiveEntry>,
    pub entries: Vec<DefinitionEntry>,
    pub connectors: Vec<ConnectorDefinition>,
    /// The entries that run in the cloud, whole: what each asks for is the cloud's to read.
    pub cloud: Vec<Value>,
    /// Whether installing it lets its code run inside the engine (ADR-040#host-code).
    pub host_code: bool,
    texts: PackageTexts,
}

fn string(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(str::to_owned)
}

fn array<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

impl PackageDefinition {
    /// The files of it that are programs.
    pub fn programs(&self) -> BTreeSet<&str> {
        let is_program = |node: &ArchiveNode| matches!(node, ArchiveNode::File { mode, .. } if mode & 0o111 != 0);
        self.tree.iter().filter(|entry| is_program(&entry.node)).map(|entry| entry.path.as_str()).collect()
    }

    /// Reads `value`, a copied package's definition: [`InstallRefusal::Rejected`] when it breaks the
    /// grammar, [`InstallRefusal::Unreadable`] when it is valid but of a form this host does not install.
    pub fn read(value: &Value) -> Result<Self, InstallRefusal> {
        let unreadable = InstallRefusal::Unreadable;
        let (json, value) = admission::canonical(value)?;
        let value = &value;
        admission::check_grammar(value).map_err(InstallRefusal::Rejected)?;
        if value.get("materialization").and_then(Value::as_str) != Some("copy") {
            return Err(unreadable("materialization"));
        }
        let id = string(value, "id").and_then(|id| PackageId::new(id).ok()).ok_or(unreadable("id"))?;
        let texts = PackageTexts::of(value).ok_or(unreadable("name"))?;
        let entries = array(value, "entries")
            .iter()
            .map(|entry| {
                Some(DefinitionEntry {
                    id: string(entry, "id")?,
                    kind: admission::ledger_entry_kind(entry.get("kind")?.as_str()?)?,
                    name: string(entry, "sourceName")?,
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(unreadable("entries"))?;
        let tree = admission::archive_tree(array(value, "tree"))?;
        Ok(Self {
            id,
            version: string(value, "version").unwrap_or_default(),
            digest: Sha256Digest::hash_bytes(json.as_bytes()),
            json,
            content: package_content_digest(&tree),
            tree,
            entries,
            connectors: connector_definitions(array(value, "entries"), array(value, "secrets")),
            cloud: cloud_entries(array(value, "entries")).cloned().collect(),
            host_code: value.pointer("/risk/hostCode").and_then(Value::as_bool).ok_or(unreadable("risk"))?,
            texts,
        })
    }

    /// [`InstallRefusal::NameIsOurs`] for a published package with a command the application brings itself.
    pub fn check_names(&self) -> Result<(), InstallRefusal> {
        let is_ours = |entry: &&DefinitionEntry| {
            entry.kind == LedgerEntryKind::Command && OWN_COMMANDS.contains(&entry.name.as_str())
        };
        let taken = self.entries.iter().find(is_ours);
        taken.map_or(Ok(()), |entry| Err(InstallRefusal::NameIsOurs(entry.name.clone())))
    }

    /// The texts in `language` (`zh`, `en`), or the definition's own when it has no translation.
    pub fn text(&self, language: &str) -> &PackageText {
        self.texts.text(language)
    }

    /// Digests of the files the package installs, which advisories may name.
    pub fn file_digests(&self) -> Vec<Sha256Digest> {
        self.tree
            .iter()
            .filter_map(|entry| match &entry.node {
                ArchiveNode::File { digest, .. } => Some(*digest),
                ArchiveNode::Directory { .. } | ArchiveNode::Symlink { .. } => None,
            })
            .collect()
    }
}

// ── connectors ───────────────────────────────────────────────────────────────────────────

/// How a connector is reached. A text that takes a value only known when the engine starts it
/// (an option, a secret, a package path) is `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectorEndpoint {
    /// A remote server, over streamable HTTP or, when it asks for it, the older event stream.
    Http { url: Option<String>, event_stream: bool },
    /// A local process.
    Stdio { command: Vec<Option<String>> },
    /// A local process that works inside an app installed on this computer.
    LocalApp { bundle_id: String, command: Vec<Option<String>> },
    /// One container image, run through the Docker Engine API.
    Container { image: String },
}

/// What a connector must be given before it can be used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectorNeeds {
    /// Ids of the secrets the user must supply.
    pub secrets: Vec<String>,
    /// The service that asks the user to sign in, when a sign-in is required.
    pub login: Option<LoginNeed>,
}

/// A required sign-in with a remote connector's service.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LoginNeed {
    pub service_id: String,
    pub server_url: String,
}

impl ConnectorNeeds {
    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty() && self.login.is_none()
    }

    /// What of it the user has to do something about. A key that `is_being_read` is none of that: nobody knows yet
    /// whether it is missing.
    #[must_use]
    pub fn of_the_user(mut self, is_being_read: impl Fn(&str) -> bool) -> Self {
        self.secrets.retain(|id| !is_being_read(id));
        self
    }
}

/// The ids of those of the `secrets` of a package that its connector `entry` is started with, also of the ones it can do
/// without: its own, and those of the package as a whole, which every process of the package is told of
/// (`CLAUDE_PLUGIN_OPTION_*`, [`crate::process`]).
pub fn secrets_for<'a>(secrets: &'a [Value], entry: &'a str) -> impl Iterator<Item = &'a str> {
    let reaches = move |need: &&Value| {
        let part = need.get("componentId").and_then(Value::as_str);
        part.is_some_and(|part| part == entry || part == "$package")
    };
    secrets.iter().filter(reaches).filter_map(|need| need.get("id").and_then(Value::as_str))
}

/// One connector a package contributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorDefinition {
    pub entry_id: String,
    pub name: String,
    pub endpoint: ConnectorEndpoint,
    pub needs: ConnectorNeeds,
}

/// A kernel `Text` made of literal parts only.
fn literal(text: &Value) -> Option<String> {
    text.as_array()?.iter().map(Value::as_str).collect()
}

fn endpoint(entry: &Value) -> ConnectorEndpoint {
    if let Some(url) = entry.get("url") {
        let event_stream = entry.get("transport").and_then(Value::as_str) == Some("sse");
        return ConnectorEndpoint::Http { url: literal(url), event_stream };
    }
    if let Some(image) = entry.pointer("/container/image").and_then(Value::as_str) {
        return ConnectorEndpoint::Container { image: image.to_owned() };
    }
    let command = array(entry, "command").iter().map(literal).collect();
    match NeededApp::of(entry) {
        Some(app) => ConnectorEndpoint::LocalApp { bundle_id: app.identifier.to_owned(), command },
        None => ConnectorEndpoint::Stdio { command },
    }
}

fn login(entry: &Value) -> Option<LoginNeed> {
    let need = entry.get("oauth").filter(|need| need.get("required").and_then(Value::as_bool) == Some(true))?;
    Some(LoginNeed {
        service_id: string(need, "serviceId").unwrap_or_default(),
        server_url: string(need, "serverUrl").unwrap_or_default(),
    })
}

/// Those of `entries` that run in the cloud.
pub fn cloud_entries<'a>(entries: impl IntoIterator<Item = &'a Value>) -> impl Iterator<Item = &'a Value> {
    entries.into_iter().filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("cloud"))
}

/// The connectors among a definition's (or a runtime snapshot's) `entries`, with the `secrets` of
/// the package that belong to each.
pub fn connector_definitions(entries: &[Value], secrets: &[Value]) -> Vec<ConnectorDefinition> {
    let required = |need: &&Value| need.get("optional").and_then(Value::as_bool) != Some(true);
    entries
        .iter()
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("mcp"))
        .filter_map(|entry| {
            let entry_id = string(entry, "id")?;
            let own = |need: &&Value| need.get("componentId").and_then(Value::as_str) == Some(entry_id.as_str());
            let needs = ConnectorNeeds {
                secrets: secrets.iter().filter(own).filter(required).filter_map(|need| string(need, "id")).collect(),
                login: login(entry),
            };
            Some(ConnectorDefinition { name: string(entry, "sourceName")?, endpoint: endpoint(entry), needs, entry_id })
        })
        .collect()
}
