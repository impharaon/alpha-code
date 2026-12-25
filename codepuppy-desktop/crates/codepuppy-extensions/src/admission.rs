//! Package admission (writer `package-admission`): from a stored `PluginPackageV2` definition and
//! what its materializer claims, the ledger row the extensions ledger may commit.
//!
//! The ledger stores a package's definition as the kernel writes it
//! (`packages/codepuppy-kernel/src/plugin-package.ts`). Admission holds it to the kernel's own
//! grammar ([`crate::decoder`]), so what is committed is what every consumer of the runtime snapshot
//! can read, then to what this host requires of a package ([`validate_definition`]), and derives the
//! row from the validated definition rather than taking it from the caller. The caller
//! supplies only what admission cannot know: where the content was materialized, the isolated
//! runtime of each host plugin and the user's host-code consent; each is checked against the
//! definition. `codepuppy-storage` commits the result; it decides nothing about it.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use codepuppy_contracts::entities::{ComponentKind, ContentDigest, InstallScope, PackageId};
use codepuppy_contracts::primitives::Sha256Digest;
use serde::Deserialize;
use serde_json::{Number, Value, json};

use crate::decoder::{decode_package, newer_revision};
use crate::package_validator::{
    AdmissionDiagnostic, AdmissionDiagnosticCode, AdmissionRejection, AdmittedContent, ArchiveEntry, ArchiveNode,
    ComponentDecl, Distribution, HostCodeDecl, NativeRuntime, OptionKind, OptionSpec, OptionValue, Ownership,
    PluginPackageV2, ScopeKind, SupportTier, check_kernel_revision, validate_definition,
};

mod linked;

/// The package grammar the validator interprets.
pub const PACKAGE_SCHEMA: &str = "codepuppy.plugin-package.v2";
/// The one capability a package definition declares a need for: running code in the engine.
pub const HOST_CODE_CAPABILITY: &str = "host-code";

/// The ledger's closed set of component kinds (`components.kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LedgerEntryKind {
    Skill,
    Agent,
    Command,
    Mcp,
    Hook,
    Lsp,
    Monitor,
    OutputStyle,
    /// Host code that runs inside the engine process.
    HostPlugin,
    /// A kind the validator has no model for; no definition can declare it.
    Cloud,
}

impl LedgerEntryKind {
    /// Whether a part of this kind runs something on this computer, so that a project does not bring it along
    /// unasked.
    pub const fn runs(self) -> bool {
        matches!(self, Self::Mcp | Self::Hook | Self::Lsp | Self::Monitor | Self::HostPlugin)
    }

    pub const ALL: [Self; 10] = [
        Self::Skill,
        Self::Agent,
        Self::Command,
        Self::Mcp,
        Self::Hook,
        Self::Lsp,
        Self::Monitor,
        Self::OutputStyle,
        Self::HostPlugin,
        Self::Cloud,
    ];

    /// The word a definition, the ledger and the engine have for it.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Agent => "agent",
            Self::Command => "command",
            Self::Mcp => "mcp",
            Self::Hook => "hook",
            Self::Lsp => "lsp",
            Self::Monitor => "monitor",
            Self::OutputStyle => "output-style",
            Self::HostPlugin => "opencode-plugin",
            Self::Cloud => "cloud",
        }
    }

    pub fn of_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.word() == word)
    }
}

/// Why an install was refused. Nothing of it may reach the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallRefusal {
    /// The definition is not JSON, or a valid one of a form this host cannot install; names the
    /// field.
    Unreadable(&'static str),
    /// The definition breaks the `PluginPackageV2` grammar or a rule of this host.
    Rejected(AdmissionRejection),
    /// The install disagrees with its validated definition; names the field.
    Contradicts(&'static str),
    /// A grant the validated definition does not ask for.
    UndeclaredGrant(String),
    /// An entry has the name of what the application brings itself.
    NameIsOurs(String),
}

/// How the materializer says the package's files are present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimedMaterialization {
    /// A content-addressed copy of `content`.
    Copy { content: ContentDigest },
    /// A link to a file the user owns; it has no captured tree to judge.
    Link,
}

/// One component the materializer says the package contributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimedComponent<'a> {
    pub entry_id: &'a str,
    pub kind: LedgerEntryKind,
    /// Isolated runtime tree of a host plugin.
    pub runtime: Option<ContentDigest>,
}

/// A capability the user granted when installing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimedGrant<'a> {
    pub capability: &'a str,
    pub source_key: Option<&'a str>,
}

/// Everything admission judges for one install or update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageAdmissionInput<'a> {
    pub package_id: PackageId,
    pub target_scope: InstallScope,
    /// The stored definition, as JSON.
    pub manifest_json: &'a str,
    /// Digest of the definition's canonical JSON, as the caller recorded it.
    pub manifest_digest: Sha256Digest,
    pub materialization: ClaimedMaterialization,
    /// The stable identity host code is bound to.
    pub source_key: Option<&'a str>,
    pub components: Vec<ClaimedComponent<'a>>,
    pub grants: Vec<ClaimedGrant<'a>>,
}

/// One component row derived from the validated definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedComponentRecord {
    pub kind: LedgerEntryKind,
    pub name: String,
    pub entry_id: String,
    pub component_digest: Sha256Digest,
    pub enabled: bool,
    /// Provenance of a host plugin's code; present exactly for [`LedgerEntryKind::HostPlugin`].
    pub policy_resources_json: Option<String>,
    pub runtime: Option<ContentDigest>,
}

/// A grant the validated definition asked for and the user gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedGrantRecord {
    pub capability: String,
    pub source_key: Option<String>,
}

/// What admission lets the ledger commit for a package, beside what the caller passed through
/// unchanged (scope, materialization, desired state and install metadata).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedLedgerPackage {
    /// The definition's canonical JSON.
    pub manifest_json: String,
    pub manifest_digest: Sha256Digest,
    /// Kept only when the package runs host code.
    pub source_key: Option<String>,
    pub components: Vec<AdmittedComponentRecord>,
    pub grants: Vec<AdmittedGrantRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DefinitionWire {
    id: String,
    name: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    presentation: Option<PresentationWire>,
    source: SourceWire,
    entries: Vec<EntryWire>,
    #[serde(default)]
    options: BTreeMap<String, OptionWire>,
    ownership: OwnershipWire,
    requires: RequiresWire,
    risk: RiskWire,
    #[serde(default)]
    tree: Option<Vec<NodeWire>>,
    #[serde(default)]
    tree_digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PresentationWire {
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct SourceWire {
    locator: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntryWire {
    kind: String,
    id: String,
    source_path: String,
    source_name: String,
    #[serde(default)]
    directory: Option<String>,
    #[serde(default)]
    default_enabled: Option<bool>,
    #[serde(default)]
    target: Option<TargetWire>,
}

#[derive(Deserialize)]
struct TargetWire {
    kind: String,
    #[serde(default)]
    package: Option<String>,
}

#[derive(Deserialize)]
struct OptionWire {
    #[serde(rename = "type")]
    kind: String,
    required: bool,
    sensitive: bool,
    #[serde(default)]
    default: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnershipWire {
    authored: String,
    curated: bool,
    distributed: String,
    support_tier: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequiresWire {
    kernel_revision: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RiskWire {
    host_code: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum NodeWire {
    Directory { path: String, mode: u32 },
    File { path: String, mode: u32, bytes: u64, digest: String },
    Symlink { path: String, target: String },
}

/// Canonical JSON: object keys sorted, no whitespace, as `canonicalJson` of the kernel writes it.
/// JavaScript orders keys by UTF-16 unit and writes every number as the double it is.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut fields: Vec<(&String, &Value)> = map.iter().collect();
            fields.sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
            let fields: Vec<String> = fields
                .into_iter()
                .map(|(key, value)| format!("{}:{}", Value::String(key.clone()), canonical_json(value)))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => format!("[{}]", items.iter().map(canonical_json).collect::<Vec<_>>().join(",")),
        Value::Number(number) => canonical_number(number),
        other => other.to_string(),
    }
}

/// `Number::toString` of ECMAScript: the shortest digits that read back as the same double, written
/// out up to 21 places before the point and 6 zeros after it.
fn canonical_number(number: &Number) -> String {
    let value = number.as_f64().unwrap_or_default();
    let shortest = format!("{:e}", value.abs());
    let (mantissa, exponent) = shortest.split_once('e').unwrap_or((&shortest, "0"));
    let digits = mantissa.replace('.', "");
    let point = exponent.parse::<i32>().unwrap_or_default().saturating_add(1);
    let places = usize::try_from(point).unwrap_or_default();
    let written = match point {
        _ if value == 0.0 => return String::from("0"),
        1..=21 if places >= digits.len() => format!("{digits:0<places$}"),
        1..=21 => format!("{}.{}", &digits[..places], &digits[places..]),
        -5..=0 => format!("0.{}{digits}", "0".repeat(usize::try_from(-point).unwrap_or_default())),
        _ => {
            let (first, rest) = digits.split_at(1);
            let fraction = if rest.is_empty() { String::new() } else { format!(".{rest}") };
            format!("{first}{fraction}e{:+}", point - 1)
        }
    };
    if value < 0.0 { format!("-{written}") } else { written }
}

/// `value` with every number spelled as the kernel spells it, beside its canonical JSON.
pub(crate) fn canonical(value: &Value) -> Result<(String, Value), InstallRefusal> {
    let text = canonical_json(value);
    let value = serde_json::from_str(&text).map_err(|_| InstallRefusal::Unreadable("definition"))?;
    Ok((text, value))
}

/// The kernel's findings about `value`; a definition for a newer app has only that one.
pub(crate) fn check_grammar(value: &Value) -> Result<(), AdmissionRejection> {
    if let Some(required) = newer_revision(value) {
        return check_kernel_revision(u32::try_from(required).unwrap_or(u32::MAX));
    }
    decode_package(value).map_err(|errors| AdmissionRejection {
        diagnostics: errors
            .into_iter()
            .map(|error| AdmissionDiagnostic {
                pointer: error.path,
                code: AdmissionDiagnosticCode::Definition(error.code),
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    })
}

fn sha256_text(text: &str) -> Option<Sha256Digest> {
    text.strip_prefix("sha256:").and_then(|hex| Sha256Digest::parse_hex(hex).ok())
}

/// The validator's kind and the ledger's kind of a definition entry.
fn entry_kind(kind: &str) -> Option<(ComponentKind, LedgerEntryKind)> {
    Some(match kind {
        "skill" => (ComponentKind::Skill, LedgerEntryKind::Skill),
        "agent" => (ComponentKind::Agent, LedgerEntryKind::Agent),
        "command" => (ComponentKind::Command, LedgerEntryKind::Command),
        "mcp" => (ComponentKind::Mcp, LedgerEntryKind::Mcp),
        "opencode-plugin" => (ComponentKind::Plugin, LedgerEntryKind::HostPlugin),
        "hook" => (ComponentKind::Hook, LedgerEntryKind::Hook),
        "lsp" => (ComponentKind::Lsp, LedgerEntryKind::Lsp),
        "monitor" => (ComponentKind::Monitor, LedgerEntryKind::Monitor),
        "output-style" => (ComponentKind::OutputStyle, LedgerEntryKind::OutputStyle),
        "cloud" => (ComponentKind::Cloud, LedgerEntryKind::Cloud),
        _ => return None,
    })
}

/// The ledger's kind of a definition entry.
pub(crate) fn ledger_entry_kind(kind: &str) -> Option<LedgerEntryKind> {
    entry_kind(kind).map(|(_, ledger)| ledger)
}

/// The archive model of a definition's `tree`.
pub(crate) fn archive_tree(nodes: &[Value]) -> Result<Vec<ArchiveEntry>, InstallRefusal> {
    nodes
        .iter()
        .map(|node| {
            let node = NodeWire::deserialize(node).map_err(|_| InstallRefusal::Unreadable("tree"))?;
            archive_entry(&node)
        })
        .collect()
}

fn option_spec(option: &OptionWire) -> Result<OptionSpec, InstallRefusal> {
    let unreadable = InstallRefusal::Unreadable("options");
    let kind = match option.kind.as_str() {
        "string" => OptionKind::Text,
        "number" => OptionKind::Number,
        "boolean" => OptionKind::Boolean,
        _ => return Err(unreadable),
    };
    let default = match &option.default {
        None => None,
        Some(Value::String(text)) => Some(OptionValue::Text(text.clone())),
        Some(Value::Number(number)) => Some(OptionValue::Number(number.clone())),
        Some(Value::Bool(flag)) => Some(OptionValue::Boolean(*flag)),
        // A sensitive option's default names a credential; it is not a value.
        Some(Value::Object(reference)) if option.sensitive && reference.contains_key("secret") => None,
        Some(_) => return Err(unreadable),
    };
    Ok(OptionSpec { kind, required: option.required, sensitive: option.sensitive, default })
}

fn archive_entry(node: &NodeWire) -> Result<ArchiveEntry, InstallRefusal> {
    Ok(match node {
        NodeWire::Directory { path, mode } => {
            ArchiveEntry { path: path.clone(), node: ArchiveNode::Directory { mode: *mode } }
        }
        NodeWire::File { path, mode, bytes, digest } => ArchiveEntry {
            path: path.clone(),
            node: ArchiveNode::File {
                mode: *mode,
                bytes: *bytes,
                digest: sha256_text(digest).ok_or(InstallRefusal::Unreadable("tree"))?,
            },
        },
        NodeWire::Symlink { path, target } => {
            ArchiveEntry { path: path.clone(), node: ArchiveNode::Symlink { target: target.clone() } }
        }
    })
}

/// The validator's identity of the entry `entry_id`. Kernel entry ids are `<kind>:<sourcePath>`
/// and contain `/`, which the validator's component-id grammar does not admit; the digest keeps
/// one identity per entry id, so a definition that repeats an entry is still refused as a
/// duplicate, while the kind and source path are judged on their own.
fn component_identity(entry_id: &str) -> String {
    format!("entry-{}", Sha256Digest::hash_bytes(entry_id.as_bytes()).to_hex())
}

/// The validator's model of `wire`, with `source_key` as the stable identity its host code is
/// bound to.
fn package_model(
    wire: &DefinitionWire,
    id: PackageId,
    source_key: Option<&str>,
) -> Result<PluginPackageV2, InstallRefusal> {
    let unreadable = InstallRefusal::Unreadable;
    let distributed = match wire.ownership.distributed.as_str() {
        "codepuppy" => Distribution::CodePuppy,
        "third-party" => Distribution::ThirdParty,
        _ => return Err(unreadable("ownership")),
    };
    let support_tier = match wire.ownership.support_tier.as_str() {
        "first-party" => SupportTier::FirstParty,
        "curated" => SupportTier::Curated,
        "community" => SupportTier::Community,
        _ => return Err(unreadable("ownership")),
    };
    let mut components = Vec::with_capacity(wire.entries.len());
    for entry in &wire.entries {
        let (kind, _) = entry_kind(&entry.kind).ok_or(unreadable("entries"))?;
        // An engine plugin module declares no privilege in the kernel grammar: it is bound to where
        // its code comes from, and the ledger records that provenance as its policy resources.
        let host_code = (kind == ComponentKind::Plugin).then(|| HostCodeDecl {
            runtime: NativeRuntime::OpenCodePlugin,
            host_code_source_key: source_key.map(str::to_owned),
            policy_resources: Some(Vec::new()),
        });
        components.push(ComponentDecl {
            id: component_identity(&entry.id),
            kind,
            source_path: entry.source_path.clone(),
            host_code,
        });
    }
    let options =
        wire.options.iter().map(|(key, option)| Ok((key.clone(), option_spec(option)?))).collect::<Result<_, _>>()?;
    let tree = wire.tree.as_deref().ok_or(unreadable("tree"))?;
    let digest = wire.tree_digest.as_deref().and_then(sha256_text).ok_or(unreadable("treeDigest"))?;
    Ok(PluginPackageV2 {
        id,
        name: wire.name.clone(),
        version: wire.version.clone().unwrap_or_default(),
        display_name: wire.presentation.as_ref().and_then(|presentation| presentation.display_name.clone()),
        ownership: Ownership {
            publisher: wire.ownership.authored.clone(),
            curated: wire.ownership.curated,
            distributed,
            support_tier,
        },
        min_kernel_revision: wire.requires.kernel_revision,
        // The kernel grammar does not restrict where a package may be installed.
        scopes: vec![ScopeKind::Global, ScopeKind::Project],
        risk_host_code: wire.risk.host_code,
        components,
        options,
        content_digest: ContentDigest::new(digest),
        archive: tree.iter().map(archive_entry).collect::<Result<_, _>>()?,
    })
}

/// The validator's model of a definition of a form this host installs.
fn read_model(value: &Value, source_key: Option<&str>) -> Result<(DefinitionWire, PluginPackageV2), InstallRefusal> {
    let unreadable = InstallRefusal::Unreadable;
    if value.get("materialization").and_then(Value::as_str) != Some("copy") {
        // A linked folder has no captured tree for the validator to judge.
        return Err(unreadable("materialization"));
    }
    // Per-platform trees are not part of the validator's model, so they cannot be admitted.
    if value.get("platformTrees").is_some() {
        return Err(unreadable("platformTrees"));
    }
    let wire = DefinitionWire::deserialize(value).map_err(|_| unreadable("definition"))?;
    let id = PackageId::new(wire.id.clone()).map_err(|_| unreadable("id"))?;
    let package = package_model(&wire, id, source_key)?;
    Ok((wire, package))
}

/// Admits `input`: its definition passes `PluginPackageV2` admission, and the ledger row is built
/// from the validated definition. Every claim the caller makes is checked against it.
pub fn admit(input: &PackageAdmissionInput<'_>) -> Result<AdmittedLedgerPackage, InstallRefusal> {
    let value: Value =
        serde_json::from_str(input.manifest_json).map_err(|_| InstallRefusal::Unreadable("definition"))?;
    let (manifest_json, value) = canonical(&value)?;
    check_grammar(&value).map_err(|mut rejection| {
        // What this host finds beside it says more precisely which path or digest is wrong.
        if newer_revision(&value).is_none()
            && let Ok((_, package)) = read_model(&value, input.source_key)
            && let Err(own) = validate_definition(&package, &input.target_scope)
        {
            rejection.diagnostics.extend(own.diagnostics);
            rejection.diagnostics.sort();
        }
        InstallRefusal::Rejected(rejection)
    })?;
    if value.get("materialization").and_then(Value::as_str) == Some("link") {
        return linked::admit_linked(input, manifest_json, &value);
    }
    let (wire, package) = read_model(&value, input.source_key)?;
    if package.id != input.package_id {
        return Err(InstallRefusal::Contradicts("packageId"));
    }
    let admitted = validate_definition(&package, &input.target_scope).map_err(InstallRefusal::Rejected)?;
    ledger_record(input, manifest_json, &value, &wire, &admitted)
}

/// The ledger row of an admitted package.
fn ledger_record(
    input: &PackageAdmissionInput<'_>,
    manifest_json: String,
    value: &Value,
    wire: &DefinitionWire,
    admitted: &AdmittedContent,
) -> Result<AdmittedLedgerPackage, InstallRefusal> {
    let contradicts = InstallRefusal::Contradicts;
    if input.materialization != (ClaimedMaterialization::Copy { content: admitted.content }) {
        return Err(contradicts("materialization"));
    }
    let manifest_digest = Sha256Digest::hash_bytes(manifest_json.as_bytes());
    if input.manifest_digest != manifest_digest {
        return Err(contradicts("manifestDigest"));
    }
    let source_key = if admitted.host_code { input.source_key } else { None };
    let mut host_code_granted = false;
    for grant in &input.grants {
        if grant.capability != HOST_CODE_CAPABILITY || !admitted.host_code || grant.source_key != source_key {
            return Err(InstallRefusal::UndeclaredGrant(grant.capability.to_owned()));
        }
        host_code_granted = true;
    }
    // The caller's component records must name exactly the definition's entries.
    let declared: Vec<(&str, LedgerEntryKind)> = wire
        .entries
        .iter()
        .filter_map(|entry| entry_kind(&entry.kind).map(|(_, kind)| (entry.id.as_str(), kind)))
        .collect();
    let named: HashSet<(&str, LedgerEntryKind)> =
        input.components.iter().map(|component| (component.entry_id, component.kind)).collect();
    if named.len() != input.components.len()
        || named.len() != declared.len()
        || !declared.iter().all(|entry| named.contains(entry))
    {
        return Err(contradicts("components"));
    }
    let tree: &[Value] = value.get("tree").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let raw_entries: &[Value] = value.get("entries").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut components = Vec::with_capacity(wire.entries.len());
    for (entry, raw) in wire.entries.iter().zip(raw_entries) {
        let (_, kind) = entry_kind(&entry.kind).ok_or(InstallRefusal::Unreadable("entries"))?;
        let directory = entry.directory.as_deref().map(|directory| format!("{directory}/"));
        let nodes: Vec<Value> = tree
            .iter()
            .filter(|node| {
                let path = node.get("path").and_then(Value::as_str).unwrap_or_default();
                path == entry.source_path
                    || (kind == LedgerEntryKind::Skill
                        && directory.as_deref().is_some_and(|directory| path.starts_with(directory)))
            })
            .cloned()
            .collect();
        let component_digest =
            Sha256Digest::hash_bytes(canonical_json(&json!({ "entry": raw, "nodes": nodes })).as_bytes());
        let host_plugin = kind == LedgerEntryKind::HostPlugin;
        let (policy_resources_json, runtime) = if host_plugin {
            let mut provenance = vec![Value::String(wire.source.locator.clone())];
            if let Some(TargetWire { kind: target, package: Some(package) }) = &entry.target
                && target == "npm"
            {
                provenance.push(Value::String(package.clone()));
            }
            let runtime = input
                .components
                .iter()
                .find(|component| component.entry_id == entry.id)
                .and_then(|component| component.runtime)
                .ok_or(contradicts("components"))?;
            (Some(canonical_json(&Value::Array(provenance))), Some(runtime))
        } else {
            (None, None)
        };
        components.push(AdmittedComponentRecord {
            kind,
            name: entry.source_name.clone(),
            entry_id: entry.id.clone(),
            component_digest,
            enabled: if host_plugin {
                host_code_granted
            } else {
                !(kind == LedgerEntryKind::Mcp && entry.default_enabled == Some(false))
            },
            policy_resources_json,
            runtime,
        });
    }
    let source_key = source_key.map(str::to_owned);
    let grants = if host_code_granted {
        vec![AdmittedGrantRecord { capability: HOST_CODE_CAPABILITY.to_owned(), source_key: source_key.clone() }]
    } else {
        Vec::new()
    };
    Ok(AdmittedLedgerPackage { manifest_json, manifest_digest, source_key, components, grants })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
