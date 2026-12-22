//! An external plugin (Claude Code, Codex, OpenCode, a skill or an MCP Registry record) converted
//! into a package at import (ADR-023#import, T08).
//!
//! The one converter is the kernel's (`packages/codepuppy-kernel/src/plugin-conversion.ts`); this
//! module does not convert. It judges a converter's output before anything of it can be installed:
//! the definition is a package this app reads, the files are exactly the ones the definition lists,
//! and what the definition says about itself is what an import is entitled to say. Nothing is
//! inherited: values the converter found in the source (a token in a header, a default secret)
//! arrive only as the names of what the user must supply again (ADR-024#inheritance).

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::Value;

use crate::admission::InstallRefusal;
use crate::definition::PackageDefinition;
use crate::package_validator::ArchiveNode;

/// Places of this app a package text can name; only this app's own packages may
/// (`packages/codepuppy-kernel/src/package-path-bindings.ts`).
const PRIVILEGED_BINDINGS: [&str; 4] = ["bundledNode", "bundledOfficePython", "appResources", "firstPartyCacheRoot"];

/// What a converter hands over: the package definition and the content of every file it lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConvertedPlugin {
    pub definition: Value,
    pub files: BTreeMap<String, Vec<u8>>,
}

/// Why a converted plugin was not accepted. Nothing of it was installed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConversionRefusal {
    #[error("the converted definition is not a package this app reads")]
    Definition(InstallRefusal),
    /// An import speaks for its author, never for this app or its curators; names the field.
    #[error("the converted definition claims a standing an import does not have")]
    ClaimsStanding(&'static str),
    #[error("the converted definition does not say where the plugin came from")]
    SourceMissing(&'static str),
    #[error("a file the converted definition lists is missing")]
    MissingFile(String),
    #[error("a converted file differs from the one its definition lists")]
    FileMismatch(String),
    #[error("the converter handed over a file its definition does not list")]
    UnlistedFile(String),
}

/// Something of the source plugin that did not survive conversion, for the user to see before
/// agreeing (never dropped silently, ADR-023#import).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversionNotice {
    pub path: String,
    pub code: String,
    pub message: String,
}

/// A converted plugin whose definition and files belong together. It is not installed: that takes
/// the user's consent to exactly [`PackageDefinition::digest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedConversion {
    pub definition: PackageDefinition,
    pub notices: Vec<ConversionNotice>,
    pub files: BTreeMap<String, Vec<u8>>,
}

fn text<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str).filter(|text| !text.trim().is_empty())
}

/// An import carries where it came from (ADR-028#source): the kind of source, its locator and,
/// for a repository or a registry, the exact version.
fn check_source(definition: &Value) -> Result<(), ConversionRefusal> {
    let missing = ConversionRefusal::SourceMissing;
    let kind = text(definition, "/source/kind").ok_or(missing("kind"))?;
    text(definition, "/source/locator").ok_or(missing("locator"))?;
    match kind {
        "git" => text(definition, "/source/commit").map(|_| ()).ok_or(missing("commit")),
        "npm" => text(definition, "/source/version")
            .and(text(definition, "/source/integrity"))
            .map(|_| ())
            .ok_or(missing("integrity")),
        // A marketplace read from a local folder has no commit to name.
        "folder" | "marketplace" | "mcp-registry" => Ok(()),
        // `listing` and `created` name this app's own catalog and the user's own packages.
        _ => Err(ConversionRefusal::ClaimsStanding("source")),
    }
}

fn check_standing(definition: &Value) -> Result<(), ConversionRefusal> {
    let claims = ConversionRefusal::ClaimsStanding;
    if text(definition, "/ownership/distributed") != Some("third-party") {
        return Err(claims("distributed"));
    }
    if text(definition, "/ownership/supportTier") != Some("community") {
        return Err(claims("supportTier"));
    }
    if definition.pointer("/ownership/curated").and_then(Value::as_bool) != Some(false) {
        return Err(claims("curated"));
    }
    if definition.get("entries").is_some_and(names_privileged_place) {
        return Err(claims("entries"));
    }
    Ok(())
}

/// Whether a text below `value` names one of [`PRIVILEGED_BINDINGS`]. The `value` of a language
/// server's settings is the author's own JSON, not a text.
fn names_privileged_place(value: &Value) -> bool {
    match value {
        Value::Object(fields) => {
            fields.get("binding").and_then(Value::as_str).is_some_and(|place| PRIVILEGED_BINDINGS.contains(&place))
                || fields.iter().any(|(field, value)| field != "value" && names_privileged_place(value))
        }
        Value::Array(items) => items.iter().any(names_privileged_place),
        _ => false,
    }
}

impl ConvertedPlugin {
    /// Accepts the converter's output when its definition reads, claims only what an import may and
    /// lists exactly the files that came with it.
    pub fn accept(self) -> Result<AcceptedConversion, ConversionRefusal> {
        let Self { definition: value, files } = self;
        let definition = PackageDefinition::read(&value).map_err(ConversionRefusal::Definition)?;
        check_source(&value)?;
        check_standing(&value)?;
        verify_files(&definition, &files)?;
        let notices = value
            .get("diagnostics")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|notice| {
                let text = |field: &str| notice.get(field).and_then(Value::as_str).unwrap_or_default().to_owned();
                ConversionNotice { path: text("path"), code: text("code"), message: text("message") }
            })
            .collect();
        Ok(AcceptedConversion { definition, notices, files })
    }
}

/// Every file `definition` lists is in `files` with its size and digest, and nothing else is.
pub fn verify_files(
    definition: &PackageDefinition,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), ConversionRefusal> {
    let mut listed = 0;
    for entry in &definition.tree {
        let ArchiveNode::File { bytes, digest, .. } = &entry.node else { continue };
        listed += 1;
        let content = files.get(&entry.path).ok_or_else(|| ConversionRefusal::MissingFile(entry.path.clone()))?;
        if u64::try_from(content.len()) != Ok(*bytes) || Sha256Digest::hash_bytes(content) != *digest {
            return Err(ConversionRefusal::FileMismatch(entry.path.clone()));
        }
    }
    if listed == files.len() {
        return Ok(());
    }
    let known: std::collections::BTreeSet<&str> = definition.tree.iter().map(|entry| entry.path.as_str()).collect();
    let extra = files.keys().find(|path| !known.contains(path.as_str()));
    Err(ConversionRefusal::UnlistedFile(extra.cloned().unwrap_or_default()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
