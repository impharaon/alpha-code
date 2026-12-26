//! The folders an engine finds the skills of the packages in, each under the name the runtime snapshot gives it.

use std::path::Path;

use super::{Cleanup, PackagesDb, entries, remove_tree};
use crate::runtime_snapshot::ExtensionRuntimeSnapshotV1;

impl PackagesDb {
    /// Removes the folders of the skills that are none of `snapshot` any more, once it is published.
    pub fn sweep_skills(&self, snapshot: &ExtensionRuntimeSnapshotV1) -> Cleanup {
        let mut cleanup = Cleanup::default();
        let is_live =
            |folder: &Path| snapshot.enabled_skill_dirs.iter().any(|live| Path::new(&live.dir).starts_with(folder));
        for package in entries(&self.engine_skills).unwrap_or_default() {
            if !is_live(&package) {
                remove_tree(&package, &mut cleanup);
                continue;
            }
            for skill in entries(&package).unwrap_or_default().iter().filter(|skill| !is_live(skill)) {
                remove_tree(skill, &mut cleanup);
            }
        }
        cleanup
    }
}
