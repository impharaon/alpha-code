//! Shared scratch roots and a recording hardening for this crate's unit tests.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, ResolvedDataLayout};

use crate::io::WriteHardening;
use crate::resolve_data_layout;

#[derive(Default)]
pub struct Counting {
    pub restricted: AtomicUsize,
    pub synced: AtomicUsize,
}

impl Counting {
    pub fn restricted(&self) -> usize {
        self.restricted.load(Ordering::SeqCst)
    }
}

impl WriteHardening for Counting {
    fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
        self.restricted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
        self.synced.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

pub struct Root(pub PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[allow(clippy::unwrap_used)]
pub fn root(name: &str) -> (Root, ResolvedDataLayout, Arc<Counting>) {
    let path = std::env::temp_dir().join(format!("cp-storage-unit-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    let layout =
        resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(path.clone()).unwrap() })
            .unwrap();
    (Root(path), layout, Arc::new(Counting::default()))
}

/// Puts something that is no file in the place of the one at `path`, so that nobody can say what it held, until the
/// answer is called.
#[allow(clippy::unwrap_used)]
pub fn out_of_reach(path: &Path) -> impl FnOnce() + use<> {
    let (path, aside) = (path.to_path_buf(), path.ancestors().nth(2).unwrap().join("out-of-reach"));
    fs::rename(&path, &aside).unwrap();
    fs::create_dir(&path).unwrap();
    move || {
        fs::remove_dir(&path).unwrap();
        fs::rename(&aside, &path).unwrap();
    }
}

/// The repository root, for published sources and samples.
pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Runs `script` with Bun from `packages/ext`, so it imports the published TypeScript sources, with
/// `env` set, and returns the JSON it prints. Bun is found through `BUN`, else on the `PATH`; without it
/// the check fails rather than passing unrun.
#[allow(clippy::unwrap_used, clippy::panic)]
pub fn published_script(script: &str, env: &[(&str, &Path)]) -> serde_json::Value {
    let bun = std::env::var_os("BUN").unwrap_or_else(|| "bun".into());
    let mut command = std::process::Command::new(&bun);
    command.args(["-e", script]).current_dir(repo().join("packages/ext"));
    for (name, value) in env {
        command.env(name, value);
    }
    let output = command.output().unwrap_or_else(|error| panic!("the published sources need Bun ({bun:?}): {error}"));
    assert!(output.status.success(), "script failed: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("script printed {}", String::from_utf8_lossy(&output.stdout)))
}
