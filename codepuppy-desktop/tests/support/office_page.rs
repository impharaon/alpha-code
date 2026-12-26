//! The page that lays out Office documents, for the tests that have a view show one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The files of the page as a package has them, built out of their source once for this program.
pub fn office_page() -> PathBuf {
    static PAGE: OnceLock<PathBuf> = OnceLock::new();
    let build = || {
        let ext = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/ext").canonicalize().unwrap();
        let page = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("office-page-{}", std::process::id()));
        let bun = std::env::var_os("BUN").unwrap_or_else(|| "bun".into());
        let mut build = Command::new(bun);
        // It would keep a cache in the home of the test, whose files a test may look at.
        build.env("BUN_RUNTIME_TRANSPILER_CACHE_PATH", "0");
        build.args(["scripts/build-office-page.ts", "--out"]).arg(&page).current_dir(ext);
        let built = build.output().expect("bun builds the page");
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        page
    };
    PAGE.get_or_init(build).clone()
}
