//! When a list of models is asked for, and what is known of the last answer (`catalog-refresher.ts`): once at
//! the start, again after a while, and whenever the user asks. A list that does not come at the start because
//! of the network or a server is tried a few times more before anybody is told.

use std::collections::BTreeSet;
use std::time::Duration;

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::models::{ModelKey, ProviderId};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;

use crate::custom_providers::{CustomProviderError, CustomProvidersV1};
use crate::{CatalogError, EngineModelsSnapshot, StoredModels};

/// How long a list is good for.
const EVERY: Duration = Duration::from_secs(30 * 60);
/// How long after one another a list that did not come at the start is tried again.
const RETRIES: [Duration; 3] = [Duration::from_secs(3), Duration::from_secs(10), Duration::from_secs(30)];

/// The custom endpoint document (`CustomProvidersDocumentV1`, the published truth file) as the domain
/// knows it. A document that is read becomes the models domain's list; one that cannot be read or
/// admitted is reported and never overwritten.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CustomListState {
    /// The start has not read the document yet.
    NotRead,
    /// No document: the engine's registrations decide which custom endpoints are offered until the
    /// first one is added, which creates it.
    #[default]
    NotStored,
    /// The document was read and is the models domain's list.
    Loaded,
    /// The document fails the published reader's checks, or an endpoint of it is not admitted. It is left
    /// untouched and edits are refused until the user has it set aside.
    Damaged,
    /// The document could not be read, or is of a later version; edits are refused. A save reads it again.
    Unreadable,
}

impl CustomListState {
    /// Why nothing is made of the endpoints that are stored while this state holds.
    pub const fn unread_error(self) -> CustomProviderError {
        match self {
            Self::Damaged => CustomProviderError::Damaged,
            Self::Unreadable => CustomProviderError::Unreadable,
            Self::NotRead | Self::NotStored | Self::Loaded => CustomProviderError::NotLoaded,
        }
    }
}

/// Correlation token for one platform catalog fetch. Answers for another epoch or an older fetch change nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformFetchTicket {
    pub epoch: AccountEpoch,
    pub seq: u64,
}

/// Correlation token for reading a previously stored platform catalog from disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredCatalogTicket {
    pub epoch: AccountEpoch,
    pub revision: u64,
}

/// Correlation token for one BYOK provider catalog fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderFetchTicket {
    pub seq: u64,
}

/// Correlation token for looking up engine registrations for one account epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegistrationTicket {
    pub epoch: AccountEpoch,
    pub seen: u64,
}

/// Correlation token for re-reading the custom endpoints document when no save has intervened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndpointsReadTicket {
    pub revision: u64,
}

/// Correlation token for restoring stored models (`LiveModels`, `ByokCatalog`, custom endpoints, BYOK keys)
/// via the engine/account link at startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredModelsTicket {
    pub epoch: AccountEpoch,
    pub platform_revision: u64,
    pub provider_seq: u64,
    pub custom_revision: u64,
}

/// Why a list fetch failed, and whether another try in a moment may succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FetchFailure {
    pub failure: ListFailure,
    pub is_passing: bool,
}

/// One pending own-service change (`(address, key, models)`) owned by [`crate::ModelsService`].
/// Invisible to snapshots, probes and other windows until both stores commit it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingServiceSave {
    pub op: u64,
    pub provider_id: ProviderId,
    pub address: String,
    pub replaced_address: Option<String>,
    pub staged_key: bool,
    pub changed_key: bool,
}

/// What becomes of a staged service key when its own-service operation settles.
/// Decided solely by this operation and its outcome, never by scanning another pending list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceKeySettlement {
    None,
    Commit { op: u64, replaced_address: Option<String>, saved: CustomProvidersV1, changed_key: bool },
    Abort { op: u64 },
    Reconcile,
}

/// How a custom endpoint document write ended on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CustomSaveOutcome {
    Saved(CustomProvidersV1),
    Refused(CustomProviderError, Option<CustomProvidersV1>),
    Unread(CustomListState),
    DefiniteFailure,
    AmbiguousFailure,
}

/// Typed events that drive list refreshes, registration lookups, custom endpoint state and switch state in
/// [`crate::ModelsService`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    BeginPlatformList {
        epoch: AccountEpoch,
        now: MonotonicInstant,
    },
    EndPlatformList,
    BeginProviderList {
        now: MonotonicInstant,
    },
    KeepProviderList {
        now: MonotonicInstant,
    },
    AskForLists {
        epoch: AccountEpoch,
        now: MonotonicInstant,
    },
    FollowLists {
        epoch: AccountEpoch,
        now: MonotonicInstant,
    },
    PlatformListUnreached {
        epoch: AccountEpoch,
        now: MonotonicInstant,
    },
    PlatformCatalogFetched {
        ticket: PlatformFetchTicket,
        now: MonotonicInstant,
        now_utc: UtcTimestamp,
        result: Result<Vec<u8>, FetchFailure>,
    },
    PlatformCatalogApplied {
        bytes: Vec<u8>,
    },
    StoredPlatformCatalogRead {
        ticket: StoredCatalogTicket,
        bytes: Option<Vec<u8>>,
        written_at: Option<UtcTimestamp>,
    },
    ProvidersCatalogFetched {
        ticket: ProviderFetchTicket,
        now: MonotonicInstant,
        result: Result<Vec<u8>, FetchFailure>,
    },
    RegistrationRead {
        ticket: RegistrationTicket,
        current_seen: u64,
        found: Result<EngineModelsSnapshot, CatalogError>,
    },
    EngineRegistered {
        epoch: AccountEpoch,
        found: Result<EngineModelsSnapshot, CatalogError>,
    },
    CustomEndpointsRestored {
        ticket: EndpointsReadTicket,
        switches_off: Option<BTreeSet<ProviderId>>,
        document: Result<Option<CustomProvidersV1>, CustomListState>,
    },
    CustomRestoreLost,
    CustomEndpointsRead {
        ticket: EndpointsReadTicket,
        document: Result<Option<CustomProvidersV1>, CustomListState>,
    },
    StoredModelsRead {
        ticket: StoredModelsTicket,
        stored: Option<Box<StoredModels>>,
        last_used: Option<ModelKey>,
    },
    CustomSaveSettled {
        outcome: CustomSaveOutcome,
    },
    ServicePairCommitted {
        saved: CustomProvidersV1,
    },
    SwitchStored(Option<BTreeSet<ProviderId>>),
}

/// What the host must carry out after [`crate::ModelsService::handle`] transitions the domain state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changed: bool,
    pub catalog_trouble_changed: bool,
    pub became_known: bool,
    pub fetch_platform: Option<PlatformFetchTicket>,
    pub fetch_providers: Option<ProviderFetchTicket>,
    pub keep_platform_bytes: Option<Vec<u8>>,
    pub keep_byok_bytes: Option<Vec<u8>>,
    pub follow_custom: Option<CustomProvidersV1>,
    pub reread_custom: bool,
    pub custom_error: Option<CustomProviderError>,
}

/// Why a list did not come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListFailure {
    Network,
    Server,
    /// It came, and this build does not read it.
    NeedsUpdate,
}

/// The rhythm of one list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListRefresh {
    /// The next time it is asked for: so long after that moment. Without one it is not.
    due: Option<(MonotonicInstant, Duration)>,
    /// How often it may still be tried before the failure counts.
    retries: usize,
    is_asked: bool,
    failure: Option<ListFailure>,
    /// The failure is not the last word: it is tried again in a moment.
    is_retrying: bool,
}

impl ListRefresh {
    /// It is wanted from now on: by a start, or by another account than before. One that is on its way
    /// already is the answer to that.
    pub const fn begin(&mut self, now: MonotonicInstant) {
        if !self.is_asked {
            self.due = Some((now, Duration::ZERO));
            self.retries = RETRIES.len();
        }
    }

    /// Nobody wants it any more, whatever is still on its way.
    pub fn end(&mut self) {
        *self = Self::default();
    }

    /// The user wants it now.
    pub const fn ask(&mut self, now: MonotonicInstant) {
        if !self.is_asked {
            self.due = Some((now, Duration::ZERO));
            self.retries = 0;
            self.is_retrying = false;
        }
    }

    /// Whether it is to be asked for at `now`; from then on it is on its way.
    pub fn is_due(&mut self, now: MonotonicInstant) -> bool {
        let is_due = |(from, after): (MonotonicInstant, Duration)| {
            u128::from(now.saturating_elapsed_since(from)) >= after.as_nanos()
        };
        if self.is_asked || !self.due.is_some_and(is_due) {
            return false;
        }
        self.is_asked = true;
        true
    }

    /// It came.
    pub const fn came(&mut self, now: MonotonicInstant) {
        *self = Self { due: Some((now, EVERY)), retries: 0, is_asked: false, failure: None, is_retrying: false };
    }

    /// It did not come because of `why`; `is_passing` when that may be over in a moment.
    pub fn failed(&mut self, now: MonotonicInstant, why: ListFailure, is_passing: bool) {
        self.is_asked = false;
        self.failure = Some(why);
        let retry = RETRIES.len().checked_sub(self.retries).and_then(|at| RETRIES.get(at)).filter(|_| is_passing);
        self.retries = if retry.is_some() { self.retries - 1 } else { 0 };
        self.due = Some((now, retry.copied().unwrap_or(EVERY)));
        self.is_retrying = retry.is_some();
    }

    /// Why the user has no newer list, once nothing tries by itself any more; and whether it is asked for again.
    pub fn trouble(&self) -> Option<(ListFailure, bool)> {
        self.failure.filter(|_| !self.is_retrying).map(|why| (why, self.is_asked))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const fn at(seconds: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(seconds * 1_000_000_000)
    }

    #[test]
    fn a_list_that_does_not_come_at_the_start_is_tried_three_times_more_before_it_is_told() {
        let mut list = ListRefresh::default();
        assert!(!list.is_due(at(9)), "nobody wants it yet");
        list.begin(at(10));
        assert!(list.is_due(at(10)));
        assert!(!list.is_due(at(500)), "it is on its way");
        for (failed, next) in [(11, 14), (15, 25), (26, 56)] {
            list.failed(at(failed), ListFailure::Network, true);
            assert_eq!(list.trouble(), None, "it is tried again by itself");
            assert!(!list.is_due(at(next - 1)));
            assert!(list.is_due(at(next)), "after {next}");
        }
        list.failed(at(60), ListFailure::Server, true);
        assert_eq!(list.trouble(), Some((ListFailure::Server, false)));
        assert!(!list.is_due(at(60 + 1799)));
        assert!(list.is_due(at(60 + 1800)));
        assert_eq!(list.trouble(), Some((ListFailure::Server, true)));
        list.came(at(1861));
        assert_eq!(list.trouble(), None);
        assert!(!list.is_due(at(1861 + 1799)));
        assert!(list.is_due(at(1861 + 1800)));
    }

    #[test]
    fn what_another_try_does_not_mend_is_told_at_once_and_the_user_can_ask_at_any_time() {
        let mut list = ListRefresh::default();
        list.begin(at(0));
        assert!(list.is_due(at(0)));
        list.failed(at(1), ListFailure::NeedsUpdate, false);
        assert_eq!(list.trouble(), Some((ListFailure::NeedsUpdate, false)));

        list.ask(at(2));
        assert!(list.is_due(at(2)));
        list.ask(at(3));
        assert!(!list.is_due(at(3)), "one that is on its way is the answer");
        assert_eq!(list.trouble(), Some((ListFailure::NeedsUpdate, true)), "told until there is an answer");
        list.failed(at(4), ListFailure::Network, true);
        assert_eq!(list.trouble(), Some((ListFailure::Network, false)), "who asked hears of the first failure");

        list.end();
        assert_eq!((list.trouble(), list.is_due(at(9_999))), (None, false), "nobody is signed in any more");
    }

    #[test]
    fn late_or_wrong_account_events_leave_the_models_domain_untouched() {
        use codepuppy_contracts::entities::EngineGeneration;
        use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId};
        use serde_json::Value;

        use crate::{Command, ModelsService, RegistrationSource};

        struct EmptySource;
        impl RegistrationSource for EmptySource {
            fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
                Ok(EngineModelsSnapshot {
                    generation: EngineGeneration::new(1),
                    facts: EngineModelFacts::Ready(Vec::new()),
                })
            }
        }

        fn catalog_bytes(models: &[&str]) -> Vec<u8> {
            const PRODUCER: &str = include_str!(
                "../../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
            );
            let mut catalog = serde_json::from_str::<Value>(PRODUCER).unwrap()["value"].take();
            catalog["data"].as_array_mut().unwrap().retain(|model| models.contains(&model["id"].as_str().unwrap()));
            catalog.to_string().into_bytes()
        }

        let e1 = AccountEpoch::new(1);
        let e2 = AccountEpoch::new(2);
        let mut service = ModelsService::new(Box::new(EmptySource), e1);
        service.configure_start(true, true, e1);
        assert!(!service.is_known());

        // Start a platform fetch and a registration lookup under epoch 1, plus a stored catalog ticket.
        let begun = service.handle(Event::BeginPlatformList { epoch: e1, now: at(1) }).unwrap();
        let p_ticket_e1 = begun.fetch_platform.unwrap();
        let stored_e1 = service.stored_catalog_ticket();
        let stored_models_e1 = service.stored_models_ticket();
        let reg_e1 = service.begin_registration_lookup(e1, true, true, 0).unwrap();

        // Advance to epoch 2 and apply epoch 2's catalog ["qwen4-max"].
        service.apply(Command::AccountChanged(e2)).unwrap();
        service.handle(Event::PlatformCatalogApplied { bytes: catalog_bytes(&["qwen4-max"]) }).unwrap();

        // Late epoch 1 fetch, late epoch 1 stored catalog, late StoredModelsRead, and late registration read all change nothing.
        let late_fetch = service
            .handle(Event::PlatformCatalogFetched {
                ticket: p_ticket_e1,
                now: at(5),
                now_utc: UtcTimestamp::from_epoch_millis(5_000),
                result: Ok(catalog_bytes(&["glm-5.3"])),
            })
            .unwrap();
        assert!(!late_fetch.changed && late_fetch.keep_platform_bytes.is_none());

        let late_stored = service
            .handle(Event::StoredPlatformCatalogRead {
                ticket: stored_e1,
                bytes: Some(catalog_bytes(&["glm-5.3"])),
                written_at: Some(UtcTimestamp::from_epoch_millis(1_000)),
            })
            .unwrap();
        assert!(!late_stored.changed);

        let late_stored_models = service
            .handle(Event::StoredModelsRead {
                ticket: stored_models_e1,
                stored: Some(Box::new(StoredModels::of_catalogs(Some(&catalog_bytes(&["glm-5.3"])), None))),
                last_used: None,
            })
            .unwrap();
        assert!(!late_stored_models.changed);

        let late_reg = service
            .handle(Event::RegistrationRead {
                ticket: reg_e1,
                current_seen: 0,
                found: Ok(EngineModelsSnapshot {
                    generation: EngineGeneration::new(2),
                    facts: EngineModelFacts::Ready(vec![EngineModelRef {
                        provider_id: ProviderId::new("codepuppy").unwrap(),
                        model_id: ModelId::new("glm-5.3").unwrap(),
                    }]),
                }),
            })
            .unwrap();
        assert!(!late_reg.changed && !service.is_known());

        let ids: Vec<&str> =
            service.catalog_facts().catalog.as_ref().unwrap().platform_models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["qwen4-max"]);

        // Epoch 2 registration + custom restore mark the domain known cleanly.
        let reg_e2 = service.begin_registration_lookup(e2, true, true, 1).unwrap();
        service
            .handle(Event::RegistrationRead {
                ticket: reg_e2,
                current_seen: 1,
                found: Ok(EngineModelsSnapshot {
                    generation: EngineGeneration::new(1),
                    facts: EngineModelFacts::Ready(Vec::new()),
                }),
            })
            .unwrap();
        let restore_ticket = service.endpoints_restore_ticket();
        let restored = service
            .handle(Event::CustomEndpointsRestored { ticket: restore_ticket, switches_off: None, document: Ok(None) })
            .unwrap();
        assert!(restored.became_known && service.is_known());

        // A background custom-endpoints read ticket minted before a save is ignored once a save begins.
        let read_ticket = service.begin_endpoints_read().unwrap();
        let entry = crate::custom_providers::CustomProviderEntryV1 {
            provider_id: ProviderId::new("lab").unwrap(),
            display_name: String::from("Lab"),
            protocol: crate::catalog_wire::ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.com/v1"),
            models: vec![crate::custom_providers::CustomModelEntryV1 {
                id: ModelId::new("m1").unwrap(),
                image_input: false,
            }],
            enabled: true,
            has_credential: true,
        };
        let saved_list = CustomProvidersV1::new(vec![entry]).unwrap();
        let pending = service.begin_service_save(
            ProviderId::new("lab").unwrap(),
            String::from("https://lab.example.com/v1"),
            false,
            false,
        );
        let _ = service.settle_service_save(pending.op, CustomSaveOutcome::Saved(saved_list));
        let stale_read =
            service.handle(Event::CustomEndpointsRead { ticket: read_ticket, document: Ok(None) }).unwrap();
        assert!(!stale_read.changed);
        assert_eq!(service.snapshot().custom_providers.as_ref().unwrap().entries().len(), 1);
    }
}
