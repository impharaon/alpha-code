//! The page that lays out Office documents, for the tests that have a view show one.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The files of the page, as the package has them. They are built when nobody did since its source changed.
pub fn office_page() -> PathBuf {
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/ui-mac").canonicalize().unwrap();
    let page = package.join("out/office-preview");
    let changed = |file: &Path| std::fs::metadata(file).and_then(|about| about.modified()).ok();
    if changed(&page.join("app.js")) < changed(&package.join("src/office-preview/index.ts")) {
        let built = Command::new("bun").arg("scripts/build-office-preview.ts").current_dir(&package).output();
        let built = built.expect("bun builds the page that lays out documents");
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    }
    page
}
