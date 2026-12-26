//! The plugins a project keeps in its own folder: what the user answered about the code of each
//! (`SPEC-opencode-js-runtime-plugins` BR-01, AC-08). A refusal is kept as well, as a package that is off, so that
//! nobody is asked twice and it can be switched on where every other package is.

use codepuppy_extensions::project_plugin::{PLUGIN_ENTRY, ProjectPlugin};

use super::*;

impl ExtensionsHost {
    /// Whether the ledger says something about `plugin` of the project at `directory`.
    pub(super) fn is_decided(&self, directory: &CanonicalDirectory, plugin: &ProjectPlugin) -> bool {
        self.plugin_row(directory, plugin).is_some()
    }

    fn plugin_row(&self, directory: &CanonicalDirectory, plugin: &ProjectPlugin) -> Option<&LedgerPackage> {
        let id = plugin.package()?;
        self.committed.packages.iter().find(|row| row.key.id == id && row.project_path.as_ref() == Some(directory))
    }

    /// Whether `package` is a file of the user whose code they have not agreed to. There is nothing to install it
    /// from: it goes on once they agree.
    pub(super) fn awaits_code_consent(&self, package: &LedgerPackage) -> bool {
        package.content.is_none() && self.committed.consent_of(package) == McpSkillConsentState::Pending
    }

    /// Records whether the code of `plugins` of `project` at `path` may run. A running engine is replaced for it
    /// once it has nothing to do, so it counts from the next message on.
    pub fn decide_project_plugins(
        &mut self,
        project: &ProjectId,
        path: &CanonicalDirectory,
        plugins: &[ProjectPlugin],
        may_run: bool,
        at: UtcTimestamp,
    ) -> Result<(), CustomizationError> {
        for plugin in plugins {
            // One that was refused before stays as it is.
            if may_run || !self.is_decided(path, plugin) {
                self.install(&linked(project, path, plugin, may_run)?, at)?;
            }
        }
        Ok(())
    }
}

/// The package `plugin` becomes, on with the user's consent and off without it.
fn linked(
    project: &ProjectId,
    path: &CanonicalDirectory,
    plugin: &ProjectPlugin,
    may_run: bool,
) -> Result<PackageInstall, CustomizationError> {
    let unreadable = CustomizationError::Refused(InstallRefusal::Unreadable("source"));
    let folder = Path::new(plugin.source()).parent().and_then(Path::to_str);
    let root = folder.and_then(|folder| CanonicalDirectory::new(folder).ok());
    let (Some(definition), Some(root)) = (plugin.definition(), root) else { return Err(unreadable) };
    let grant =
        GrantRecord { capability: HOST_CODE_CAPABILITY.to_owned(), source_key: Some(plugin.source().to_owned()) };
    Ok(PackageInstall {
        package_id: definition.id,
        scope: LedgerScope::Project { project: project.clone(), path: path.clone() },
        manifest_json: definition.json,
        manifest_digest: definition.digest,
        materialization: Materialization::Link { root },
        desired_state: if may_run { DesiredState::Enabled } else { DesiredState::Disabled },
        source_key: Some(plugin.source().to_owned()),
        install_metadata_json: None,
        preinstalled: false,
        components: vec![ComponentRecord {
            kind: LedgerComponentKind::HostPlugin,
            name: plugin.file().to_owned(),
            entry_id: PLUGIN_ENTRY.to_owned(),
            // Admission derives the digest, the switch and where its code comes from.
            component_digest: definition.digest,
            enabled: may_run,
            policy_resources_json: None,
            runtime: None,
        }],
        grants: may_run.then_some(grant).into_iter().collect(),
    })
}
