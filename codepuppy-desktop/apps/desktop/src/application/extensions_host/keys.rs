//! The keys of the packages and the key store of the system, which may ask the user before it answers, so that nobody
//! holds the host meanwhile.
//!
//! What a package has is opened by one at a time ([`KeyQuestion`]). What it is given is sealed first, and what that is for
//! may be another by the time the key store answers: whoever commits anything with it gets it from
//! [`ExtensionsHost::given`] alone, which looks at that ([`codepuppy_extensions::asked`]).

use std::sync::{Condvar, PoisonError};
use std::time::Duration;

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

/// The question the key store has for the user before it opens what is sealed. One at a time has it asked; whoever else
/// needs something of that waits for the answer, but only for as long as anything is needed of it.
#[derive(Default)]
pub(super) struct KeyQuestion {
    now: Mutex<Question>,
    moved: Condvar,
}

#[derive(Default)]
struct Question {
    is_asked: bool,
    /// Something of a package that is on is sealed.
    is_needed: bool,
    /// Something of that was never asked for: whoever shows the packages has that done next.
    is_due: bool,
}

impl Question {
    /// Whether somebody is to answer something that is still needed.
    const fn is_open(&self) -> bool {
        self.is_asked && self.is_needed
    }
}

/// Whoever has it asked, until this is dropped.
struct Asking<'a>(&'a KeyQuestion);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        lock(&self.0.now).is_asked = false;
        self.0.moved.notify_all();
    }
}

impl KeyQuestion {
    /// What is on has these `secrets` from now on.
    pub(super) fn follow(&self, secrets: &PackageSecrets) {
        let mut now = lock(&self.now);
        (now.is_needed, now.is_due) = (!secrets.plan().is_empty(), !secrets.plan_unasked().is_empty());
        self.moved.notify_all();
    }

    /// The turn to ask, once nobody else does. `None` where nothing is needed any more.
    fn turn(&self) -> Option<Asking<'_>> {
        let open = self.moved.wait_while(lock(&self.now), |now| now.is_open());
        let mut now = open.unwrap_or_else(PoisonError::into_inner);
        now.is_needed.then(|| {
            now.is_asked = true;
            Asking(self)
        })
    }

    /// Waits until whoever asks or is about to has the answer, or nothing of it is needed, and no longer than `limit`.
    fn over_within(&self, limit: Duration) {
        drop(self.moved.wait_timeout_while(lock(&self.now), limit, |now| now.is_open() || now.is_due));
    }
}

impl ExtensionsHost {
    /// Has the key store of the system open what is sealed of the packages that are on. It may ask the user, so `host`
    /// is nobody's meanwhile, and no two ask at once: whoever comes second finds what the first was told, or goes on as
    /// soon as nothing of it is needed any more. An answer counts for what it was asked about, so what was committed or
    /// switched on since is asked for anew. Never from a frame, nor from work that others wait for.
    pub(in crate::application) fn open_secrets(host: &Mutex<Self>) {
        let question = Arc::clone(&lock(host).asks);
        if lock(host).sealed(PackageSecrets::plan).is_none() {
            return;
        }
        let Some(_asking) = question.turn() else { return };
        // It may be open by now, or of a package that is off.
        let mut due = lock(host).sealed(PackageSecrets::plan);
        while let Some(plan) = due {
            let answer = plan.run();
            let mut host = lock(host);
            host.take_opened(answer);
            due = host.sealed(PackageSecrets::plan_unasked);
        }
    }

    /// The keys of the packages that are on for which the key store has not answered yet.
    pub(in crate::application) fn being_read(&self) -> Vec<SecretNeed> {
        self.committed.secrets.plan_unasked()
    }

    /// Whether everything is open of the packages that are on, once the key store has answered what it is asked at the
    /// moment. Nobody waits longer than `limit` for that, and nothing is asked here.
    pub(in crate::application) fn is_open_within(host: &Mutex<Self>, limit: Duration) -> bool {
        let question = Arc::clone(&lock(host).asks);
        question.over_within(limit);
        lock(host).sealed(PackageSecrets::plan).is_none()
    }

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
