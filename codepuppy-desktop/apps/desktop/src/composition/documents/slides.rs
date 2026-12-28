//! The slides of a presentation for the preview, as the office program of the installation draws them: the engine runs
//! it in its fence, on the program and the Python its documents are made with. It is never fetched for a preview, and
//! what was drawn once is kept by what it was drawn from and with.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::layout::ResolvedDataLayout;

use super::super::pinned_files::PinnedFiles;

/// What an installation draws slides with, and where in the data root.
pub struct SlideKit {
    files: Arc<PinnedFiles>,
    /// The folder everything the installation carries lies in.
    resources: PathBuf,
    data: PathBuf,
}

impl SlideKit {
    pub(in super::super) fn of(files: &Arc<PinnedFiles>, resources: &Path, layout: &ResolvedDataLayout) -> Self {
        Self { files: Arc::clone(files), resources: resources.to_path_buf(), data: layout.root().to_path_buf() }
    }
}
