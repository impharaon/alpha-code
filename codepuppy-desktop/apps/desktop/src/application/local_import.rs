//! Reads the file of another tool the user named, for the Customization Center to import (ADR-023#import).
//! Nothing but that file is read, and of a skill the folder it is in: that folder is the skill.

use std::path::Path;

use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_extensions::conversion::ConvertedPlugin;
use codepuppy_extensions::conversion::local::{LocalFile, LocalFileRefusal, convert};
use codepuppy_platform::directory_identity;
use codepuppy_platform::filesystem::{FolderFiles, read_folder, read_named_file};

use super::extensions_host::CustomizationError;

const SKILL: &str = "SKILL.md";
/// The largest definition that is read, and the largest folder of a skill.
const DEFINITION_CAP: u64 = 4 * 1024 * 1024;
const SKILL_CAP: u64 = 32 * 1024 * 1024;
const SKILL_ENTRIES: usize = 1_000;

/// Converts what is at `path`: a Markdown file is an agent, one that is named `SKILL.md` a skill, any
/// other file an MCP configuration. A folder stands for the skill in it.
pub(super) fn read_import(path: &Path) -> Result<ConvertedPlugin, CustomizationError> {
    let folder = directory_identity(path).ok();
    let named = folder.map_or_else(|| path.to_path_buf(), |folder| folder.canonical.join(SKILL));
    let (real, content) = read_named_file(&named, DEFINITION_CAP).map_err(CustomizationError::ImportUnread)?;
    let is = |ending: &str| real.extension().is_some_and(|own| own.eq_ignore_ascii_case(ending));
    let file = if real.file_name().is_some_and(|name| name == SKILL) {
        let folder = real.parent().unwrap_or(&real);
        let FolderFiles { files, programs } =
            read_folder(folder, SKILL_ENTRIES, SKILL_CAP).map_err(CustomizationError::ImportUnread)?;
        LocalFile::Skill { files, programs }
    } else if is("md") {
        LocalFile::Agent(content)
    } else {
        let document =
            parse_jsonc(&content).map_err(|_| CustomizationError::ImportUnfit(LocalFileRefusal::NoServers))?;
        LocalFile::Servers(document)
    };
    convert(&real.to_string_lossy(), file).map_err(CustomizationError::ImportUnfit)
}
