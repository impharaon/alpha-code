//! Keys on their way to a package. The key store of the system seals them, and may ask the user before it does, so that
//! nobody holds the host meanwhile and what they are for may be another by the time it answers. Whoever commits anything
//! with them gets them from [`ExtensionsHost::given`] alone, which looks at that ([`codepuppy_extensions::asked`]).

use codepuppy_extensions::asked::{Installed, KeysFor, Stands};

use super::*;

/// The keys `K` of one package, still to be sealed or sealed, with what stood there as they were asked for.
pub struct KeysOf<K> {
    package: PackageKey,
    of: KeysFor,
    stood: Stands,
    keys: K,
}

impl KeysOf<SecretSealPlan> {
    /// Whether there are none, so that nobody is asked for anything.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Seals them. The key store of the system may ask the user: never from a frame, nor with the extensions host.
    pub fn seal(self) -> Result<KeysOf<SealedSecrets>, CustomizationError> {
        let Self { package, of, stood, keys } = self;
        Ok(KeysOf { package, of, stood, keys: keys.run()? })
    }
}

impl<K> KeysOf<K> {
    pub(super) const fn package(&self) -> &PackageKey {
        &self.package
    }
}

impl ExtensionsHost {
    /// The credentials `keys` of `package`, which are for what `of` says, to be [sealed](KeysOf::seal) without this host.
    pub(super) fn keys_of(
        &mut self,
        package: PackageKey,
        of: KeysFor,
        keys: Keys,
    ) -> Result<KeysOf<SecretSealPlan>, CustomizationError> {
        let keys = self.db(self.last_seen)?.secret_seal_plan(package.clone(), keys);
        let stood = self.stands(&package, &of);
        Ok(KeysOf { package, of, stood, keys })
    }

    fn stands(&self, package: &PackageKey, of: &KeysFor) -> Stands {
        let there = self.committed.runtime(package).map(|there| Installed {
            version: there.manifest_digest,
            option_defs: there.option_defs.as_ref(),
            secrets: &there.secrets,
            options: &there.options,
            refs: &there.secret_refs,
        });
        of.stands(self.removals.stamp(package), there)
    }

    /// The keys that were `sealed`, for a commit that puts them where they were asked for. Where that is not there any
    /// more as it was, nothing comes of them: they are gone with this answer, and what is there stays.
    pub(super) fn given(&mut self, sealed: KeysOf<SealedSecrets>) -> Result<SealedSecrets, CustomizationError> {
        // What is there is what is committed, also of a change that is yet to be published.
        self.settle(self.last_seen).ok();
        let KeysOf { package, of, stood, keys } = sealed;
        if self.stands(&package, &of) == stood { Ok(keys) } else { Err(CustomizationError::Changed) }
    }
}
