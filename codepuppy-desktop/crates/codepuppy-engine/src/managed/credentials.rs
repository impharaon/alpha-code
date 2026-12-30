//! The credentials a managed engine works by: the one table it gets, what of it it was handed and said to work by, and
//! that one that had to go without gets them as soon as they can be told.
//!
//! Neither owner of a part of the table knows of the other: whoever knows both, and has the pipe of the engine, is its
//! [`CredentialPipe`]. Nothing begins a thread here. Where somebody has to go for it ([`EngineCredentials::recover`]) this
//! says so, and whoever has the threads goes or says that nobody can.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codepuppy_account::{EndpointUrl, ModelAccess, ServiceAt};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, Sha256Hasher};
use codepuppy_models::byok_adapter;

use super::RevisionDelivery;
use crate::client::wire::lock;
use crate::sidecar_wire::{CredentialRefEntry, CredentialUse, CredentialsReply, CredentialsSnapshot, CredentialsTable};

/// The credential file names the engine asks for (`codepuppy-secret-files.ts`): the platform's, and
/// what stands before the id and the address of a custom endpoint. A built-in provider has its own name.
const PLATFORM_CREDENTIAL: &str = "CODEPUPPY_API_KEY";
const CUSTOM_PROVIDER_CREDENTIAL: &str = "custom-provider--";

/// How long the extension of an engine may take to work by a table.
const CREDENTIALS_RECEIPT: Duration = Duration::from_secs(10);
/// Between two attempts to give an engine credentials it had to load without or did not confirm, at first
/// and at most (`createCredentialRecovery` of `sidecar-credentials.ts`).
const RECOVERY_PAUSE: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(10)];

/// There is no table for an engine now: one of the owners cannot tell its part, or the engine does not run yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoTable;

/// Waits for as long as it is told for the engine to say that it works by a table it was pushed.
pub type Confirmation = Arc<dyn Fn(Duration) -> RevisionDelivery + Send + Sync>;

/// What counts for one engine now, and what carries that to it.
pub trait CredentialPipe {
    /// What its account calls models with; `Ok(None)` once another account is the current one.
    fn models(&self) -> Result<Option<ModelAccess>, NoTable>;
    /// The credentials of the connectors it runs.
    fn connectors(&self) -> Result<Vec<CredentialRefEntry>, NoTable>;
    fn push(&self, snapshot: CredentialsSnapshot) -> Result<Confirmation, NoTable>;
    /// Asks it to load its configuration once more, with the table of `revision`, when nothing runs in it.
    fn reload(&self, revision: u64);
    /// Nothing is given to it any more.
    fn is_gone(&self) -> bool;
    /// Waits for `time` before it is tried again, less when the engine goes.
    fn rest(&self, time: Duration);
}

/// Where the engines of one data root name their credentials. Nothing is stored there for them: the values travel over
/// their pipes only.
#[derive(Clone, Debug)]
pub struct CredentialNames(PathBuf);

impl CredentialNames {
    /// The names in the folder `secrets`.
    pub const fn below(secrets: PathBuf) -> Self {
        Self(secrets)
    }

    fn path(&self, name: &str) -> Option<String> {
        self.0.join(name).to_str().map(str::to_owned)
    }

    /// Where an engine looks for the credential of the platform; `None` when the folder has no name an engine can be told.
    pub fn platform(&self) -> Option<String> {
        self.path(PLATFORM_CREDENTIAL)
    }

    /// The credentials of `models` under the names the engine looks them up by, and those of
    /// `connectors`. `None` when two of them claim one name: one would be read for the other.
    fn table(&self, models: ModelAccess, connectors: Vec<CredentialRefEntry>) -> Option<(CredentialsTable, Given)> {
        let of_connectors = CredentialsTable::new(connectors.clone()).ok()?.digest();
        let mut entries = connectors;
        let mut add = |name: &str, value| -> Option<()> {
            entries.push(CredentialRefEntry::new(self.path(name)?, value, CredentialUse::Inline).ok()?);
            Some(())
        };
        for (provider, key) in models.provider_keys {
            if let Some(adapter) = byok_adapter(provider.as_str()) {
                add(adapter.key_env, key)?;
            }
        }
        for (service, key) in models.service_keys {
            add(&service_credential(&service), key)?;
        }
        let mut platform = None;
        if let Some(access) = models.platform {
            platform = access.credential.is_some().then_some(access.base_url);
            // An empty one says that it has ended: a call waits for the next one (`platform-credential-header.ts`).
            add(PLATFORM_CREDENTIAL, access.credential.unwrap_or_else(|| Redacted::new(String::new())))?;
        }
        let table = CredentialsTable::new(entries).ok()?;
        let given = Given { platform, connectors: Some(of_connectors), table: Some(table.digest()) };
        Some((table, given))
    }
}

/// The name the engine looks up the key of a service the user added by: of the service and the address the key was
/// given for (`customProviderSecretName`). An engine that has read another address finds none.
fn service_credential(service: &ServiceAt) -> String {
    let address = Sha256Digest::hash_bytes(service.address.as_bytes());
    format!("{CUSTOM_PROVIDER_CREDENTIAL}{}@{address}", service.provider.as_str())
}

/// Where `models` calls the platform, while it has a credential for it.
fn usable_endpoint(models: &ModelAccess) -> Option<&EndpointUrl> {
    models.platform.as_ref().filter(|platform| platform.credential.is_some()).map(|platform| &platform.base_url)
}

/// Tells the keys the user has for providers of their own from any others.
fn told_apart(models: &ModelAccess) -> Sha256Digest {
    let mut keys = Sha256Hasher::new();
    let known = models.provider_keys.iter().map(|(provider, key)| [provider.as_str(), "", key.expose_secret()]);
    let services = models.service_keys.iter();
    let services = services.map(|(at, key)| [at.provider.as_str(), at.address.as_str(), key.expose_secret()]);
    for part in known.chain(services).flatten() {
        // Of equal length each, so that no two lists read the same.
        keys.update(Sha256Digest::hash_bytes(part.as_bytes()).as_bytes());
    }
    keys.finalize()
}

/// The credentials an engine was given, told apart without keeping one.
#[derive(Clone, PartialEq, Eq)]
struct Given {
    /// The platform's endpoint, while there is a credential that goes with it.
    platform: Option<EndpointUrl>,
    /// Of the entries of the connectors; `None` where they could not be told.
    connectors: Option<Sha256Digest>,
    /// Of the whole table; `None` for one without the entries of the connectors.
    table: Option<Sha256Digest>,
}

/// The tables an engine was handed since its start.
struct Handed {
    /// The last one that was sent, which says nothing yet of what the engine works by.
    last: Given,
    /// Those of its connectors in the one it was to load its configuration by last: it reads them only then.
    loads: Option<Sha256Digest>,
    /// The number of the last one that was pushed.
    revision: u64,
    /// The word of the engine that it works by that one, until it was heard, and since when it is due.
    receipt: Option<(Confirmation, Instant)>,
}

impl Handed {
    /// Whether the engine should have said by now that it works by the last table it was pushed.
    fn is_overdue(&mut self) -> bool {
        self.receipt.take_if(|(confirmed, _)| confirmed(Duration::ZERO) == RevisionDelivery::Applied);
        self.receipt.as_ref().is_some_and(|(_, since)| since.elapsed() >= RECOVERY_PAUSE[0])
    }

    /// The number of the table it is pushed so, and its word for it.
    fn push(
        &mut self,
        pipe: &dyn CredentialPipe,
        credentials: CredentialsTable,
        given: Given,
    ) -> Result<(u64, Confirmation), NoTable> {
        let revision = self.revision.saturating_add(1);
        let confirmed = pipe.push(CredentialsSnapshot { revision, credentials })?;
        (self.last, self.revision) = (given, revision);
        self.receipt = Some((Arc::clone(&confirmed), Instant::now()));
        Ok((revision, confirmed))
    }
}

/// Where it stands with the credentials an engine has to be given once more.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Recovery {
    #[default]
    NotNeeded,
    /// Somebody goes for it.
    UnderWay,
    /// Nobody could.
    Due,
}

/// The credentials of one engine, from its start until it is gone.
pub struct EngineCredentials {
    names: CredentialNames,
    /// The platform's endpoint it was started for.
    endpoint: Option<EndpointUrl>,
    /// The keys of providers it was started with, as [`told_apart`]. They are part of what it loaded then.
    provider_keys: Sha256Digest,
    /// Held from the moment a table is put together until it was sent, so none overtakes a later one.
    handed: Mutex<Handed>,
    recovery: Mutex<Recovery>,
}

impl EngineCredentials {
    /// Those of an engine that starts with what `models` are called with now, and the table for it. Without those of its
    /// `connectors` it starts all the same: a chat needs none of them, and they follow as soon as they can be told.
    /// `None` when two of them claim one name.
    pub fn at_start(
        names: &CredentialNames,
        mut models: ModelAccess,
        connectors: Option<Vec<CredentialRefEntry>>,
    ) -> Option<(CredentialsTable, Self)> {
        // One that starts without a good credential is replaced once there is one.
        models.platform.take_if(|platform| platform.credential.is_none());
        let (provider_keys, is_whole) = (told_apart(&models), connectors.is_some());
        let (table, mut given) = names.table(models, connectors.unwrap_or_default())?;
        if !is_whole {
            (given.connectors, given.table) = (None, None);
        }
        let endpoint = given.platform.clone();
        let handed = Mutex::new(Handed { loads: given.connectors, last: given, revision: 0, receipt: None });
        Some((table, Self { names: names.clone(), endpoint, provider_keys, handed, recovery: Mutex::default() }))
    }

    /// The platform's endpoint it was started for; `None` where it calls no models there.
    pub const fn endpoint(&self) -> Option<&EndpointUrl> {
        self.endpoint.as_ref()
    }

    /// Whether it calls the platform, whose credential ended by now.
    pub fn has_expired(&self, models: &ModelAccess) -> bool {
        self.endpoint.is_some() && usable_endpoint(models).is_none()
    }

    /// Whether it was started for another endpoint of the platform than `models` is for. One whose credential ended is
    /// still for the same.
    pub fn is_for_another(&self, models: &ModelAccess) -> bool {
        !self.has_expired(models) && usable_endpoint(models) != self.endpoint.as_ref()
    }

    /// Whether the user has other keys for providers of their own by now than those it was started with.
    pub fn has_other_keys(&self, models: &ModelAccess) -> bool {
        told_apart(models) != self.provider_keys
    }

    /// Whether it started without those of its connectors.
    pub fn started_without(&self) -> bool {
        lock(&self.handed).last.table.is_none()
    }

    /// The table that counts for it now. What goes with one endpoint is never handed to an engine that
    /// calls another, and one whose account is gone has an empty table until it has ended.
    fn table(&self, pipe: &dyn CredentialPipe) -> Result<(CredentialsTable, Given), NoTable> {
        let Some(mut models) = pipe.models()? else {
            return self.names.table(ModelAccess::default(), Vec::new()).ok_or(NoTable);
        };
        models.platform.take_if(|platform| Some(&platform.base_url) != self.endpoint.as_ref());
        let connectors = pipe.connectors()?;
        self.names.table(models, connectors).ok_or(NoTable)
    }

    fn push_current(&self, pipe: &dyn CredentialPipe) -> Result<(u64, Confirmation), NoTable> {
        let mut handed = lock(&self.handed);
        let (credentials, given) = self.table(pipe)?;
        handed.push(pipe, credentials, given)
    }

    /// Gives it the table that counts now, which it takes for its next call, and waits up to `limit` for its word.
    pub fn push(&self, pipe: &dyn CredentialPipe, limit: Duration) -> RevisionDelivery {
        self.push_current(pipe).map_or(RevisionDelivery::NotDelivered, |(_, confirmed)| confirmed(limit))
    }

    /// Gives it the table that counts now when that is another than it was sent, or one it did not
    /// confirm in time. Returns whether it has to load once more for it ([`Self::recover`]): it may have loaded without
    /// the credential of the platform, or there is no table to give it now.
    pub fn keep_current(&self, pipe: &dyn CredentialPipe) -> bool {
        let mut handed = lock(&self.handed);
        let Ok((credentials, given)) = self.table(pipe) else { return true };
        if handed.last == given && !handed.is_overdue() {
            return false;
        }
        let went_without = handed.last.platform != given.platform;
        handed.push(pipe, credentials, given).is_err() || went_without
    }

    /// Answers its question for the credentials that count now, which it asks whenever it loads the
    /// configuration of a folder: with those, or with none, but never with what it once had. Returns whether it has to go
    /// without.
    pub fn tell(&self, pipe: &dyn CredentialPipe, answer: impl FnOnce(CredentialsReply)) -> bool {
        let mut handed = lock(&self.handed);
        match self.table(pipe) {
            Ok((credentials, given)) => {
                handed.last = given;
                answer(CredentialsReply::Current(credentials));
                false
            }
            Err(NoTable) => {
                answer(CredentialsReply::Unavailable);
                true
            }
        }
    }

    /// Whether it was sent the table that counts now and was to load what its connectors have there, or nothing is sent to
    /// it any more. Whoever sent it the table may have had another reason.
    pub fn was_told(&self, pipe: &dyn CredentialPipe) -> bool {
        let handed = lock(&self.handed);
        match self.table(pipe) {
            Ok((_, given)) => handed.last == given && handed.loads == given.connectors || pipe.is_gone(),
            Err(NoTable) => pipe.is_gone(),
        }
    }

    // ── what it had to load without ──────────────────────────────────────────────────────────

    /// It loaded without credentials, or with others than count now. Returns whether somebody is to go for them now
    /// ([`Self::recover`]): one does at a time.
    pub fn is_to_recover(&self) -> bool {
        std::mem::replace(&mut *lock(&self.recovery), Recovery::UnderWay) != Recovery::UnderWay
    }

    /// Nobody could go for them, so whoever looks at [`Self::is_due`] has somebody go.
    pub fn nobody_goes(&self) {
        *lock(&self.recovery) = Recovery::Due;
    }

    /// Whether they are due and nobody goes for them.
    pub fn is_due(&self) -> bool {
        *lock(&self.recovery) == Recovery::Due
    }

    /// Gives it the credentials as soon as they can be told, and asks it to load once more when nothing runs in it. Nobody
    /// ends it for that. For a thread that may wait, once it [is to](Self::is_to_recover).
    pub fn recover(&self, pipe: &dyn CredentialPipe) {
        loop {
            let is_given = self.give_again(pipe);
            *lock(&self.recovery) = Recovery::NotNeeded;
            // What moved while it was being told: whoever told it so left it to this thread.
            if !is_given || self.was_told(pipe) || !self.is_to_recover() {
                return;
            }
        }
    }

    /// Gives it the table that counts until it works by it. `false` when nothing is given to it any more.
    fn give_again(&self, pipe: &dyn CredentialPipe) -> bool {
        let [mut pause, longest] = RECOVERY_PAUSE;
        while !pipe.is_gone() {
            if let Ok((revision, confirmed)) = self.push_current(pipe)
                && confirmed(CREDENTIALS_RECEIPT) == RevisionDelivery::Applied
            {
                let mut handed = lock(&self.handed);
                handed.loads = handed.last.connectors;
                pipe.reload(revision);
                return true;
            }
            pipe.rest(pause);
            pause = longest.min(pause * 2);
        }
        false
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::fs;
    use std::io::Read;

    use codepuppy_account::PlatformModels;
    use codepuppy_contracts::models::ProviderId;
    use codepuppy_platform::{ManagedChild, ProcessSpec, own_executable};

    use super::*;

    /// What a case has happen to the engine at some moment.
    type Happens<'a> = &'a dyn Fn(&Engine<'_>);

    /// An engine with one connector, and whoever knows its credentials. It keeps what it was given and asked for, and how
    /// long somebody rested in between.
    struct Engine<'a> {
        models: RefCell<Option<ModelAccess>>,
        /// The key of its connector, while that can be told.
        connector: Cell<Option<&'static str>>,
        /// What it says to the tables it is pushed, in their order, and to every later one that it works by it.
        says: RefCell<VecDeque<RevisionDelivery>>,
        rested: Happens<'a>,
        reloaded: Happens<'a>,
        pushed: RefCell<Vec<CredentialsSnapshot>>,
        reloads: RefCell<Vec<u64>>,
        rests: RefCell<Vec<u64>>,
        is_gone: Cell<bool>,
    }

    impl<'a> Engine<'a> {
        fn new(
            models: ModelAccess,
            connector: Option<&'static str>,
            rested: Happens<'a>,
            reloaded: Happens<'a>,
        ) -> Self {
            Self {
                models: RefCell::new(Some(models)),
                connector: Cell::new(connector),
                says: RefCell::default(),
                rested,
                reloaded,
                pushed: RefCell::default(),
                reloads: RefCell::default(),
                rests: RefCell::default(),
                is_gone: Cell::new(false),
            }
        }

        fn pushes(&self) -> usize {
            self.pushed.borrow().len()
        }
    }

    impl CredentialPipe for Engine<'_> {
        fn models(&self) -> Result<Option<ModelAccess>, NoTable> {
            Ok(self.models.borrow().clone())
        }

        fn connectors(&self) -> Result<Vec<CredentialRefEntry>, NoTable> {
            self.connector.get().map(|key| vec![of_connector(key)]).ok_or(NoTable)
        }

        fn push(&self, snapshot: CredentialsSnapshot) -> Result<Confirmation, NoTable> {
            self.pushed.borrow_mut().push(snapshot);
            let said = self.says.borrow_mut().pop_front().unwrap_or(RevisionDelivery::Applied);
            Ok(Arc::new(move |_| said))
        }

        fn reload(&self, revision: u64) {
            self.reloads.borrow_mut().push(revision);
            (self.reloaded)(self);
        }

        fn is_gone(&self) -> bool {
            self.is_gone.get()
        }

        fn rest(&self, time: Duration) {
            self.rests.borrow_mut().push(time.as_secs());
            (self.rested)(self);
        }
    }

    const fn nothing(_: &Engine<'_>) {}

    fn secret(value: &str) -> Redacted<String> {
        Redacted::new(value.to_owned())
    }

    fn of_connector(key: &str) -> CredentialRefEntry {
        CredentialRefEntry::new("/connectors/notes", secret(key), CredentialUse::Inline).unwrap()
    }

    /// The models of the platform at `place`, for which there is this `credential`.
    fn models_at(place: &str, credential: Option<&str>) -> ModelAccess {
        let base_url = EndpointUrl::parse_override(&format!("https://{place}.example.com")).unwrap();
        let platform = Some(PlatformModels { base_url, credential: credential.map(secret) });
        ModelAccess { platform, ..ModelAccess::default() }
    }

    fn started(models: &ModelAccess, connector: Option<&str>) -> (CredentialsTable, EngineCredentials) {
        let names = CredentialNames::below(PathBuf::from("/secrets"));
        EngineCredentials::at_start(&names, models.clone(), connector.map(|key| vec![of_connector(key)])).unwrap()
    }

    /// Red where one that went without is tried once and given up, or is asked to load by a table it did not take: its
    /// connectors would have no credentials until the next engine.
    #[test]
    fn one_that_went_without_gets_them_as_soon_as_they_can_be_told_and_then_loads_once_more() {
        let models = models_at("models", Some("one"));
        let (table, credentials) = started(&models, None);
        assert_eq!((table.len(), credentials.started_without()), (1, true), "it starts all the same");
        let rested = |engine: &Engine<'_>| {
            if engine.rests.borrow().len() == 6 {
                engine.connector.set(Some("ready"));
            }
        };
        let engine = Engine::new(models, None, &rested, &nothing);
        engine.says.borrow_mut().push_back(RevisionDelivery::Unanswered);
        assert!(credentials.keep_current(&engine), "there is no table to give it");
        assert_eq!([(); 2].map(|()| credentials.is_to_recover()), [true, false], "one goes at a time");
        credentials.recover(&engine);
        assert_eq!(engine.rests.take(), [1, 2, 4, 8, 10, 10, 10]);
        let whole =
            engine.pushed.borrow().iter().map(|pushed| (pushed.revision, pushed.credentials.len())).collect::<Vec<_>>();
        assert_eq!(
            (whole, engine.reloads.take()),
            (vec![(1, 2), (2, 2)], vec![2]),
            "it did not say that it took the first"
        );
        assert!(credentials.was_told(&engine) && !credentials.started_without() && !credentials.is_due());
    }

    /// Red where whoever tells it ends once it was told: what moved meanwhile was left to them, and nobody would say it.
    #[test]
    fn what_moves_while_somebody_tells_it_is_told_by_the_same_one() {
        let models = models_at("models", Some("one"));
        let (_, credentials) = started(&models, Some("first"));
        let moves = |engine: &Engine<'_>| {
            if engine.reloads.borrow().len() == 1 {
                engine.connector.set(Some("next"));
                assert!(!credentials.is_to_recover(), "somebody is at it");
            }
        };
        let engine = Engine::new(models, Some("second"), &nothing, &moves);
        assert!(!credentials.was_told(&engine) && credentials.is_to_recover());
        credentials.recover(&engine);
        assert_eq!((engine.pushes(), engine.reloads.take()), (2, vec![1, 2]));
        assert!(credentials.was_told(&engine) && credentials.is_to_recover(), "and the next one may go again");
    }

    /// Red where a recovery that nobody could go for counts as one that is under way: no later one would ever go.
    #[test]
    fn what_nobody_could_go_for_is_due_until_somebody_does_and_ends_with_the_engine() {
        let models = models_at("models", Some("one"));
        let (_, credentials) = started(&models, None);
        assert!(credentials.is_to_recover() && !credentials.is_due());
        credentials.nobody_goes();
        assert!(
            credentials.is_due() && credentials.is_to_recover() && !credentials.is_due(),
            "whoever looks next goes"
        );
        let goes = |engine: &Engine<'_>| engine.is_gone.set(true);
        let engine = Engine::new(models, None, &goes, &nothing);
        credentials.recover(&engine);
        assert_eq!((engine.rests.take(), engine.pushes(), engine.reloads.take()), (vec![1], 0, vec![]));
        assert!(!credentials.is_due(), "nothing is given to one that is gone");
    }

    /// Red where every look sends a table, or where one the engine never confirmed counts as one it works by.
    #[test]
    fn it_is_pushed_a_table_where_another_one_counts_or_the_last_was_not_confirmed() {
        let (_, credentials) = started(&models_at("models", Some("one")), Some("ready"));
        let engine = Engine::new(models_at("models", Some("one")), Some("ready"), &nothing, &nothing);
        engine.says.borrow_mut().push_back(RevisionDelivery::Unanswered);
        assert_eq!((credentials.keep_current(&engine), engine.pushes()), (false, 0), "it has that one");
        engine.models.replace(Some(models_at("models", Some("renewed"))));
        assert_eq!([(); 2].map(|()| (credentials.keep_current(&engine), engine.pushes())), [(false, 1); 2]);
        lock(&credentials.handed).receipt.as_mut().unwrap().1 -= RECOVERY_PAUSE[0];
        assert_eq!(
            [(); 2].map(|()| (credentials.keep_current(&engine), engine.pushes())),
            [(false, 2); 2],
            "it is late"
        );
        // Of another endpoint it gets nothing, and of an account that is gone not even the connectors.
        engine.models.replace(Some(models_at("elsewhere", Some("theirs"))));
        assert_eq!(credentials.push(&engine, Duration::ZERO), RevisionDelivery::Applied);
        engine.models.replace(None);
        assert_eq!(credentials.push(&engine, Duration::ZERO), RevisionDelivery::Applied);
        let sizes = engine.pushed.borrow().iter().map(|pushed| pushed.credentials.len()).collect::<Vec<_>>();
        assert_eq!(sizes, [2, 2, 1, 0]);
    }

    /// Red where an engine whose credential only ended counts as one of somebody else: it would be ended for a renewal.
    #[test]
    fn one_whose_credential_ended_is_still_for_the_same_endpoint() {
        let (_, credentials) = started(&models_at("models", Some("one")), Some("ready"));
        let says = |models: &ModelAccess| (credentials.has_expired(models), credentials.is_for_another(models));
        assert_eq!(says(&models_at("models", Some("renewed"))), (false, false));
        assert_eq!(says(&models_at("models", None)), (true, false));
        assert_eq!(says(&models_at("elsewhere", Some("one"))), (false, true));
        let mut keyed = models_at("models", Some("one"));
        assert!(!credentials.has_other_keys(&keyed));
        keyed.provider_keys.push((ProviderId::new("relay").unwrap(), secret("own")));
        assert!(credentials.has_other_keys(&keyed), "it reads those only as it loads its configuration");
        // One that starts without a good credential was started for no endpoint, and is replaced once there is one.
        let (_, without) = started(&models_at("models", None), Some("ready"));
        assert!(without.endpoint().is_none() && without.is_for_another(&models_at("models", Some("one"))));
    }

    /// While the credentials of its connectors cannot be told, the table is refused rather than built without them.
    #[test]
    fn a_question_is_answered_with_all_that_counts_now_or_with_none() {
        let models = models_at("models", Some("one"));
        let (_, credentials) = started(&models, Some("ready"));
        let engine = Engine::new(models, None, &nothing, &nothing);
        let told = RefCell::new(Vec::new());
        let asks = || credentials.tell(&engine, |answer| told.borrow_mut().push(answer));
        assert!(asks(), "it has to go without");
        engine.connector.set(Some("ready"));
        assert!(!asks());
        let told = told.take();
        let [CredentialsReply::Unavailable, CredentialsReply::Current(table)] = told.as_slice() else {
            panic!("never what it once had")
        };
        assert_eq!(table.len(), 2);
    }

    /// The engine reads by itself where a service of the user is, and asks for the key by that address: of the keys
    /// a service has while it moves it takes the one of the address it read, and without that one none.
    #[test]
    fn the_engine_asks_for_the_key_of_the_address_it_has_read() {
        let root = own_executable().unwrap().with_extension("key-names");
        let service = |address: &str| ServiceAt {
            provider: ProviderId::new("relay").unwrap(),
            address: format!("https://{address}.example.com/v1"),
        };
        let asks = |read: &str, keyed: &[&str]| -> Option<String> {
            let names: Vec<String> = keyed.iter().map(|address| service_credential(&service(address))).collect();
            let input = serde_json::json!({
                "root": root.to_str().unwrap(), "names": names, "document": { "v": 1, "providers": [
                    { "id": "relay", "name": "Relay", "compat": "openai", "baseURL": service(read).address, "models": ["m"] }
                ] },
            });
            let imports = "import { mkdirSync, writeFileSync } from 'node:fs'\n\
                import { basename, dirname } from 'node:path'\n\
                import { buildCodePuppyModelConfig } from './host/main/codepuppy-models'\n\
                import { customProviderTruthPath } from './host/main/custom-provider-truth'";
            let main = "const path = customProviderTruthPath(root)\n\
                mkdirSync(dirname(path), { recursive: true })\n\
                writeFileSync(path, JSON.stringify(document) + '\\n')\n\
                const credential = (file) => (names.includes(basename(file)) ? 'sk-some' : undefined)\n\
                const { provider } = buildCodePuppyModelConfig(root, { credential })\n\
                const key = provider.relay?.options.apiKey\n\
                console.log(JSON.stringify(key ? basename(key.slice(0, -1)) : null))";
            let script = format!("{imports}\nconst {{ root, names, document }} = {input}\n{main}");
            let ext = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../packages/ext");
            let bun = ProcessSpec::new("/bin/sh", ext).arg("-c").arg("exec \"${BUN:-bun}\" -e \"$1\"").arg("sh");
            let bun = bun.arg(&script).inherit_env(&["PATH", "TMPDIR", "BUN"]);
            let mut printed = String::new();
            ManagedChild::spawn(&bun).unwrap().take_stdout().unwrap().read_to_string(&mut printed).unwrap();
            serde_json::from_str(&printed).unwrap()
        };
        assert_eq!(asks("a", &["a", "b"]), Some(service_credential(&service("a"))), "it has not moved yet");
        assert_eq!(asks("b", &["a", "b"]), Some(service_credential(&service("b"))));
        assert_eq!(asks("a", &["b"]), None, "an engine that read the address before gets no key of the new one");
        fs::remove_dir_all(&root).unwrap();
    }
}
