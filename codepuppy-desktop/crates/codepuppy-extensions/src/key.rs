//! What an installed package is known by, made here and nowhere else (writer `packages-ledger`).
//!
//! The engine makes the same names by itself (`packages/ext/host/shared/package-key.ts`, `skillProjectionLeaf` of
//! `extension-runtime-snapshot-read.ts`): both are held to the samples in `published.json` of T08.

use codepuppy_contracts::entities::{CanonicalDirectory, InstallScope, PackageId, ProjectId};
use codepuppy_contracts::primitives::Sha256Digest;

/// An installed package: its id, for everybody or for one project. Installed for two of them it is two packages.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PackageKey {
    pub id: PackageId,
    pub scope: InstallScope,
}

impl PackageKey {
    /// The ledger's own key for its project; nothing where it is for everybody.
    pub fn project(&self) -> Option<&str> {
        match &self.scope {
            InstallScope::Global => None,
            InstallScope::Project { project_id } => Some(project_id.as_str()),
        }
    }

    /// [`counts_in`] where the project that is open is known by the ledger's own key.
    pub fn counts_with(&self, open: Option<&ProjectId>) -> bool {
        self.project().is_none_or(|own| open.is_some_and(|open| open.as_str() == own))
    }
}

/// The name of the folder of `package`, installed for the project of the key `project` or, without one, for everybody.
pub fn package_folder(project: Option<&str>, package: &str) -> String {
    let scope = if project.is_some() { "project" } else { "global" };
    short(&format!("{scope}\n{}\n{package}", project.unwrap_or_default()))
}

/// The name of what belongs to the part `entry` of a package, in the folder of that package.
pub fn part_folder(entry: &str) -> String {
    short(entry)
}

/// The key the engine knows the project at `path` by, and compares with that of the folder it runs in
/// (`directoryKey` of `codepuppy-runtime-plugins.ts`, `readProjectTrustEntry` of `project-trust-truth.ts`). The
/// ledger's own key for a project is another one, and means nothing to it.
pub fn engine_project_key(path: &str) -> String {
    Sha256Digest::hash_bytes(path.as_bytes()).to_hex()
}

/// Whether what is installed for `project` counts in `folder`; without one it counts everywhere.
///
/// It counts in the project it was installed for and in no other folder, one inside that project among them when it is
/// opened by itself (`SPEC-project-mcp-installation` AC-02, `SPEC-plugin-helper-and-hub` AC-16). The engine goes by
/// the same rule (`package-scope.ts`).
pub fn counts_in(project: Option<&CanonicalDirectory>, folder: &CanonicalDirectory) -> bool {
    project.is_none_or(|project| project == folder)
}

/// The digest of `text`, cut to what the layout names folders with.
fn short(text: &str) -> String {
    let mut hex = Sha256Digest::hash_bytes(text.as_bytes()).to_hex();
    hex.truncate(32);
    hex
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::tests::corpus::published;

    #[test]
    fn every_name_is_the_one_the_engine_makes() {
        let samples = published();
        let of = |name: &str| samples[name].as_array().unwrap().clone();
        let text = |of: &serde_json::Value, name: &str| of[name].as_str().unwrap().to_owned();
        for sample in of("keys") {
            let project = text(&sample, "scopeKey");
            let project = (sample["scope"] == "project").then_some(project.as_str());
            assert_eq!(package_folder(project, &text(&sample, "packageId")), text(&sample, "key"), "{sample}");
        }
        for sample in of("projects") {
            assert_eq!(engine_project_key(&text(&sample, "path")), text(&sample, "scopeKey"), "{sample}");
        }
        for sample in of("leaves") {
            assert_eq!(part_folder(&text(&sample, "entryId")), text(&sample, "leaf"), "{sample}");
        }
    }
}
