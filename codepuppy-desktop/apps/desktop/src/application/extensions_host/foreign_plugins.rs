//! Plugins that are installed in another tool, as the import list brings them over. Which there are, what each is and
//! which of them the user is asked about first is said by [`codepuppy_extensions::foreign_import`].

use super::*;

/// An entry of another tool whose files are unpacked and whose keys are sealed, and of which nothing is installed yet.
pub(in crate::application) enum ForeignEntry {
    /// It is there as it is.
    IsThere,
    Part(Box<KeysOf<SealedSecrets>>),
    Plugin {
        files: Box<PackageFiles>,
        was_there: bool,
    },
}

impl ForeignEntry {
    /// Gets `item` ready. The key store of the system may ask the user meanwhile: nobody waits for `host`, and this is
    /// never called from a frame.
    pub(in crate::application) fn of(
        item: &ForeignBatchItem,
        host: &Mutex<ExtensionsHost>,
        account: AccountEpoch,
        at: UtcTimestamp,
    ) -> Result<Self, ForeignFailure> {
        if !item.is_plugin() {
            let keys = lock(host).keys_of_foreign(item, at)?;
            return keys.seal().map(|keys| Self::Part(Box::new(keys))).map_err(foreign_failure_of);
        }
        let Some((fetch, was_there)) = lock(host).foreign_plugin(item, account, at)? else {
            return Ok(Self::IsThere);
        };
        let files = Box::new(fetch.run().map_err(foreign_failure_of)?);
        Ok(Self::Plugin { files, was_there })
    }
}

impl ExtensionsHost {
    /// Installs `item`, which is `ready`. Returns whether it was not there already.
    pub(in crate::application) fn install_from_outside(
        &mut self,
        item: &ForeignBatchItem,
        ready: ForeignEntry,
        at: UtcTimestamp,
    ) -> Result<bool, ForeignFailure> {
        match ready {
            ForeignEntry::IsThere => Ok(false),
            ForeignEntry::Part(keys) => self.install_foreign(item, *keys, at),
            ForeignEntry::Plugin { files, was_there } => self.install_foreign_plugin(*files, was_there, at),
        }
    }

    fn install_foreign_plugin(
        &mut self,
        files: PackageFiles,
        was_there: bool,
        at: UtcTimestamp,
    ) -> Result<bool, ForeignFailure> {
        let is_there = self.install_files(files, at).map_err(foreign_failure_of)?;
        is_there.then_some(!was_there).ok_or(ForeignFailure::Removed)
    }

    /// The plugin `item` is, without code of its own, to be installed the way one from a folder is: its parts get names
    /// nobody else has. With it goes whether it is there already; `None` where nothing is left to do about it then.
    fn foreign_plugin(
        &mut self,
        item: &ForeignBatchItem,
        account: AccountEpoch,
        at: UtcTimestamp,
    ) -> Result<Option<(Box<PackageFetch>, bool)>, ForeignFailure> {
        self.observe(at);
        let plugin = item.plugin.clone()?;
        let package = ToInstall::taken_over(plugin, &item.extracted).map_err(|why| foreign_failure_of(why.into()))?;
        let key = PackageKey { id: package.definition.id.clone(), scope: InstallScope::Global };
        if self.removals.removed_since(&key, item.removal_stamp) {
            return Err(ForeignFailure::Removed);
        }
        let decision = self.decide_now(&package.definition, None, InstallConsent::Package, false);
        let is_there = decision.map_err(foreign_failure_of)? == InstallDecision::IsThere;
        let install = PendingConsent { package, scope: LedgerScope::Global };
        let step = self.go_on(install, InstallAnswer::default(), InstallConsent::Package, account);
        let InstallStep::Fetch(fetch) = step.map_err(foreign_failure_of)? else { return Ok(None) };
        Ok(Some((fetch, is_there)))
    }
}
