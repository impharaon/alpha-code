//! An external plugin (Claude Code, Codex, OpenCode, a skill or an MCP Registry record) converted
//! into a package at import (ADR-023#import, T08).
//!
//! [`plugin`] converts a whole one and [`local`] the single files a user names, both as the kernel's converter would
//! (`packages/codepuppy-kernel/src/plugin-conversion.ts`). This module judges a converter's output, whichever it is
//! from, before anything of it can be installed:
//! the definition is a package this app reads, the files are exactly the ones the definition lists,
//! and what the definition says about itself is what an import is entitled to say. Nothing is
//! inherited: values the converter found in the source (a token in a header, a default secret)
//! arrive only as the names of what the user must supply again (ADR-024#inheritance).

use std::collections::BTreeMap;

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::Value;

use crate::admission::InstallRefusal;
use crate::definition::{PackageDefinition, PackageTexts};
use crate::package_validator::ArchiveNode;
use crate::provenance::NotRunning;

pub(crate) mod frontmatter;
pub mod local;
pub mod plugin;
pub mod registry;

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
    /// The field it is about, when it is about one.
    pub field: Option<String>,
    pub code: String,
    pub message: String,
    /// What of the original does not run here, where that is what it says.
    pub not_running: Option<NotRunning>,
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
/// for a repository or a registry, the exact version. `is_own` says that this app made it for the user.
fn check_source(definition: &Value, is_own: bool) -> Result<(), ConversionRefusal> {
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
        "created" if is_own => Ok(()),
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
    Ok(())
}

impl ConvertedPlugin {
    /// Validated package id declared by the converted definition.
    pub fn package_id(&self) -> Result<PackageId, ConversionRefusal> {
        let id = self.definition.get("id").and_then(Value::as_str).unwrap_or_default();
        PackageId::new(id).map_err(|_| ConversionRefusal::Definition(InstallRefusal::Unreadable("id")))
    }

    /// Display name declared by the converted definition (falling back to the package id).
    pub fn display_name(&self, language: &str, fallback_id: &PackageId) -> String {
        PackageTexts::of(&self.definition)
            .map(|texts| texts.text(language).name.clone())
            .unwrap_or_else(|| fallback_id.as_str().to_owned())
    }

    /// Accepts the converter's output when its definition reads, claims only what an import may and
    /// lists exactly the files that came with it.
    pub fn accept(self) -> Result<AcceptedConversion, ConversionRefusal> {
        self.judged(false)
    }

    /// The same for one this app made of what the assistant wrote for the user, and that says so of its source.
    pub fn accept_own(self) -> Result<AcceptedConversion, ConversionRefusal> {
        self.judged(true)
    }

    fn judged(self, is_own: bool) -> Result<AcceptedConversion, ConversionRefusal> {
        let Self { definition: value, files } = self;
        let definition = PackageDefinition::read(&value).map_err(ConversionRefusal::Definition)?;
        check_source(&value, is_own)?;
        check_standing(&value)?;
        verify_files(&definition, &files)?;
        let notices = value
            .get("diagnostics")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|notice| {
                let text = |field: &str| notice.get(field).and_then(Value::as_str).unwrap_or_default().to_owned();
                let field = notice.get("field").and_then(Value::as_str).map(str::to_owned);
                let not_running = NotRunning::of(notice);
                let (path, code, message) = (text("path"), text("code"), text("message"));
                ConversionNotice { path, field, code, message, not_running }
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

/// The files `definition` lists, when `read` has every one of them as it lists it.
pub fn files_there(
    definition: &PackageDefinition,
    read: impl Fn(&str) -> Option<Vec<u8>>,
) -> Option<BTreeMap<String, Vec<u8>>> {
    let listed = definition.tree.iter().filter(|entry| matches!(entry.node, ArchiveNode::File { .. }));
    let files = listed.map(|entry| Some((entry.path.clone(), read(&entry.path)?))).collect::<Option<_>>()?;
    verify_files(definition, &files).is_ok().then_some(files)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests;
