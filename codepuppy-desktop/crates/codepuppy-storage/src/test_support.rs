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
