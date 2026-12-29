//! The libraries of the page that draws formulas and diagrams, for the tests that have it draw one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Their files as a package has them, made ready once for this program.
pub fn drawing_libraries() -> PathBuf {
    static LIBRARIES: OnceLock<PathBuf> = OnceLock::new();
    let build = || {
        let ext = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/ext").canonicalize().unwrap();
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("drawing-page-{}", std::process::id()));
        let bun = std::env::var_os("BUN").unwrap_or_else(|| "bun".into());
        let mut build = Command::new(bun);
        // It would keep a cache in the home of the test, whose files a test may look at.
        build.env("BUN_RUNTIME_TRANSPILER_CACHE_PATH", "0");
        build.args(["scripts/build-drawing-page.ts", "--out"]).arg(&folder).current_dir(ext);
        let built = build.output().expect("bun makes the libraries ready");
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        folder
    };
    LIBRARIES.get_or_init(build).clone()
}
