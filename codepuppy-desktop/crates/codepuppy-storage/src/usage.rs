//! How much this application keeps on this computer (`storage-usage.ts` of the released client). The disk is read here,
//! off the frame.

use std::fs;
use std::path::Path;

use codepuppy_contracts::layout::{EngineStoragePaths, LayoutKey, ResolvedDataLayout};
use codepuppy_settings::storage::{StorageKind, StorageUsage};

/// Where the application and its engine keep the files of one data root.
#[derive(Clone, Debug)]
pub struct StoragePlaces {
    layout: ResolvedDataLayout,
    engine: EngineStoragePaths,
}

impl StoragePlaces {
    pub const fn new(layout: ResolvedDataLayout, engine: EngineStoragePaths) -> Self {
        Self { layout, engine }
    }

    /// Where `kind` is kept. No place lies in another.
    fn of(&self, kind: StorageKind) -> Vec<&Path> {
        let at = |key| self.layout.path(key);
        match kind {
            StorageKind::Chats => vec![&self.engine.data_home],
            StorageKind::Extensions => {
                [LayoutKey::Packages, LayoutKey::Runtime, LayoutKey::Runtimes, LayoutKey::Connectors].map(at).to_vec()
            }
            // What the package managers fetched for the assistant they fetch again.
            StorageKind::Cache => vec![at(LayoutKey::Cache), at(LayoutKey::PackageManagers), &self.engine.cache_home],
            StorageKind::Backups => vec![at(LayoutKey::Backups)],
        }
    }

    /// How much there is of each kind. No link is followed, and what cannot be read counts for nothing.
    pub fn measure(&self) -> StorageUsage {
        StorageUsage::new(|kind| self.of(kind).into_iter().map(bytes_at).fold(0, u64::saturating_add))
    }
}

/// The bytes of every file at `place` and below it.
fn bytes_at(place: &Path) -> u64 {
    let (mut bytes, mut left) = (0_u64, vec![place.to_path_buf()]);
    while let Some(at) = left.pop() {
        match fs::symlink_metadata(&at) {
            Ok(found) if found.is_dir() => {
                left.extend(fs::read_dir(&at).into_iter().flatten().flatten().map(|entry| entry.path()));
            }
            Ok(found) if found.is_file() => bytes = bytes.saturating_add(found.len()),
            _ => {}
        }
    }
    bytes
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::PathBuf;

    use codepuppy_contracts::layout::EngineStorageRoots;

    use super::*;
    use crate::test_support::root;
    use crate::{EngineStorageInput, resolve_engine_storage_paths};

    #[test]
    fn what_is_kept_is_added_up_by_kind_and_no_link_is_followed() {
        let (root, layout, _) = root("usage");
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let engine = resolve_engine_storage_paths(&EngineStorageInput {
            layout: &layout,
            roots: &roots,
            database_override: None,
        })
        .unwrap();
        let places = StoragePlaces::new(layout.clone(), engine.clone());
        assert_eq!(places.measure(), StorageUsage::default(), "nothing is there yet");
        let write = |at: PathBuf, bytes: usize| {
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, vec![b'x'; bytes]).unwrap();
        };
        let at = |key| layout.path(key).to_path_buf();
        write(engine.database.clone(), 1_000);
        write(engine.data.join("snapshot/a/b/c"), 200);
        write(at(LayoutKey::Packages).join("abc/SKILL.md"), 30);
        write(at(LayoutKey::Runtime).join("def/index.mjs"), 4);
        write(at(LayoutKey::Libreoffice).join("soffice"), 500);
        write(at(LayoutKey::Connectors).join("one.json"), 6);
        write(at(LayoutKey::Models).join("list.json"), 70);
        write(at(LayoutKey::PackageManagers).join("npm/x"), 8);
        write(engine.cache.join("bin"), 900);
        write(at(LayoutKey::Backups).join("chats.db"), 11);
        // None of these is of a kind.
        write(at(LayoutKey::Settings), 5_000);
        if Path::new("/bin/ln").is_file() {
            let outside = root.0.join("outside");
            write(outside.join("large"), 9_999);
            let link = |to: &Path, at: PathBuf| {
                assert!(std::process::Command::new("/bin/ln").arg("-s").args([to, &at]).status().unwrap().success());
            };
            link(&outside, at(LayoutKey::Cache).join("elsewhere"));
            link(&outside.join("large"), at(LayoutKey::Backups).join("large"));
        }
        let kinds: Vec<_> = places.measure().kinds().collect();
        let expected = [
            (StorageKind::Chats, 1_200),
            (StorageKind::Extensions, 540),
            (StorageKind::Cache, 978),
            (StorageKind::Backups, 11),
        ];
        assert_eq!(kinds, expected);
    }
}
