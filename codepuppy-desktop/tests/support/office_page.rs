//! The page that lays out Office documents, for the tests that have a view show one.

use std::path::{Path, PathBuf};

/// The files of the page, as the package has them.
pub fn office_page() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/samples/office-preview").canonicalize().unwrap()
}
