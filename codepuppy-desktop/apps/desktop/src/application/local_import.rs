//! Reads a local file or skill folder named by the user for the Customization Center (ADR-023#import).

use std::path::{Path, PathBuf};

use codepuppy_contracts::system::SystemFailure;
use codepuppy_engine::jsonc::parse_jsonc;
use codepuppy_extensions::conversion::ConvertedPlugin;
use codepuppy_extensions::conversion::local::{self, FieldMatch, LocalFile, LocalFileRefusal, LocalImportKind};
use codepuppy_platform::directory_identity;
use codepuppy_platform::filesystem::{FolderFiles, read_folder, read_named_file};

use super::extensions_host::CustomizationError;
use super::*;

/// Reads and converts `path` using the conversion domain's file classification and read caps. With it comes what became of
/// the fields of a skill or an agent.
pub(super) fn read_import(path: &Path) -> Result<(ConvertedPlugin, Vec<FieldMatch>), CustomizationError> {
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
    local::convert_with_fields(&real.to_string_lossy(), file).map_err(CustomizationError::ImportUnfit)
}

impl DesktopHost {
    /// The window [`SystemAsk::ChooseImport`] opened for `window` was closed: with a file, without one, or it never came.
    /// The file is read as one whose path was typed, and its path stands in the field should that fail.
    ///
    /// [`SystemAsk::ChooseImport`]: crate::shell::SystemAsk::ChooseImport
    pub(crate) fn import_chosen(&self, window: WindowId, chosen: Result<Vec<PathBuf>, SystemFailure>) {
        let refused = || HostError::OperationRefused(Message::CustomizationImportFailed);
        let done = match chosen.map(|files| files.into_iter().next()) {
            Ok(None) => return,
            Ok(Some(file)) => file.into_os_string().into_string().map_err(|_| refused()).and_then(|path| {
                self.core.borrow_mut().own::<ExtensionsScope>().type_import(window, path);
                self.customization_action(window, CustomizationAction::Import)
            }),
            Err(_) => Err(refused()),
        };
        let mut core = self.core.borrow_mut();
        if let Err(error) = done {
            core.windows.tell(window, error);
        }
        core.kernel.redraw();
    }
}
