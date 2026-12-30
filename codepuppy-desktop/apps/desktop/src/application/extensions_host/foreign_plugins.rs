//! Plugins that are installed in another tool, as the import list brings them over. Which there are, what each is and
//! which of them the user is asked about first is said by [`codepuppy_extensions::foreign_import`].

use super::*;

/// An entry of another tool whose files are unpacked, and of which nothing is installed yet. With `K` its keys are sealed.
pub(in crate::application) enum ForeignEntry<K = SealedSecrets> {
    /// It is there as it is.
    IsThere,
    Part(Box<KeysOf<K>>),
    Plugin {
        files: Box<PackageFiles<K>>,
        was_there: bool,
    },
}

impl ForeignEntry<SecretSealPlan> {
    /// Gets `item` ready, all but its keys. Reads and writes files, so never from a frame; nobody waits for `host`
    /// meanwhile.
    pub(in crate::application) fn of(
        item: &ForeignBatchItem,
        host: &Mutex<ExtensionsHost>,
        account: AccountEpoch,
        at: UtcTimestamp,
    ) -> Result<Self, ForeignFailure> {
        if !item.is_plugin() {
            return lock(host).keys_of_foreign(item, at).map(|keys| Self::Part(Box::new(keys)));
        }
        let Some((fetch, was_there)) = lock(host).foreign_plugin(item, account, at)? else {
            return Ok(Self::IsThere);
        };
        let files = Box::new(fetch.run().map_err(foreign_failure_of)?);
        Ok(Self::Plugin { files, was_there })
    }

    /// Whether it comes with no key, so that nobody is asked for one.
    pub(in crate::application) fn is_plain(&self) -> bool {
        match self {
            Self::IsThere => true,
            Self::Part(keys) => keys.is_empty(),
            Self::Plugin { files, .. } => files.is_plain(),
        }
    }

    /// Seals the keys it comes with, about which the key store of the system may ask the user.
    pub(in crate::application) fn seal(self) -> Result<ForeignEntry, ForeignFailure> {
        Ok(match self {
            Self::IsThere => ForeignEntry::IsThere,
            Self::Part(keys) => ForeignEntry::Part(Box::new(keys.seal().map_err(foreign_failure_of)?)),
            Self::Plugin { files, was_there } => {
                let files = Box::new(files.seal().map_err(foreign_failure_of)?);
                ForeignEntry::Plugin { files, was_there }
            }
        })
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
