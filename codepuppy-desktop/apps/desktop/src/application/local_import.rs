//! Reads a local file or skill folder named by the user for the Customization Center (ADR-023#import).

use std::path::Path;

use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_extensions::conversion::ConvertedPlugin;
use codepuppy_extensions::conversion::local::{self, LocalFile, LocalFileRefusal, LocalImportKind};
use codepuppy_platform::directory_identity;
use codepuppy_platform::filesystem::{FolderFiles, read_folder, read_named_file};

use super::extensions_host::CustomizationError;

/// Reads and converts `path` using the conversion domain's file classification and read caps.
pub(super) fn read_import(path: &Path) -> Result<ConvertedPlugin, CustomizationError> {
    let dir = directory_identity(path).ok();
    let plan = local::entry_plan(dir.as_ref().map_or(path, |d| d.canonical.as_path()), dir.is_some());
    let (real, content) = read_named_file(&plan.entry, plan.max_bytes).map_err(CustomizationError::ImportUnread)?;
    let file = match local::classify_import(&real) {
        LocalImportKind::Skill { max_entries, max_bytes } => {
            let FolderFiles { files, programs } = read_folder(real.parent().unwrap_or(&real), max_entries, max_bytes)
                .map_err(CustomizationError::ImportUnread)?;
            LocalFile::Skill { files, programs }
        }
        LocalImportKind::Agent => LocalFile::Agent(content),
        LocalImportKind::Servers => {
            let doc =
                parse_jsonc(&content).map_err(|_| CustomizationError::ImportUnfit(LocalFileRefusal::NoServers))?;
            LocalFile::Servers(doc)
        }
    };
    local::convert(&real.to_string_lossy(), file).map_err(CustomizationError::ImportUnfit)
}
