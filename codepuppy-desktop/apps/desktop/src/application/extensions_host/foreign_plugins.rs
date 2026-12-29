//! Plugins that are installed in another tool, as the import list brings them over. Which there are, what each is and
//! which of them the user is asked about first is said by [`codepuppy_extensions::foreign_import`].

use super::*;

impl ExtensionsHost {
    /// Installs the plugin `item` is, without code of its own, the way one from a folder is: its parts get names nobody
    /// else has. Returns whether it was not there already.
    pub(in crate::application) fn install_foreign_plugin(
        &mut self,
        item: &ForeignBatchItem,
        account: AccountEpoch,
        at: UtcTimestamp,
    ) -> Result<bool, ForeignFailure> {
        self.observe(at);
        let plugin = item.plugin.clone()?;
        let package = ToInstall::taken_over(plugin, &item.extracted).map_err(|why| foreign_failure_of(why.into()))?;
        let key = PackageKey { id: package.definition.id.clone(), scope: InstallScope::Global };
        if self.removals.removed_since(&key, item.removal_stamp) {
            return Err(ForeignFailure::Removed);
        }
        let install = PendingConsent { package, scope: LedgerScope::Global };
        let step = self.go_on(install, InstallAnswer::default(), InstallConsent::Package, account);
        let InstallStep::Fetch(files) = step.map_err(foreign_failure_of)? else { return Ok(false) };
        let is_there = files.run().and_then(|files| self.install_files(files, at)).map_err(foreign_failure_of)?;
        is_there.then_some(true).ok_or(ForeignFailure::Removed)
    }
}
