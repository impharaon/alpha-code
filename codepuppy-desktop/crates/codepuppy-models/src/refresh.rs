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
/// A list that is this old may lack what there is by now.
const OLD_AFTER_MILLIS: i64 = 24 * 60 * 60 * 1_000;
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
    /// The user asked for it, and hears what became of that.
    is_by_hand: bool,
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
        self.is_by_hand = true;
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
        // What comes around by itself is no answer to the user.
        self.is_by_hand &= self.due.is_some_and(|(_, after)| after != EVERY);
        true
    }

    /// It came.
    pub fn came(&mut self, now: MonotonicInstant) {
        *self = Self { due: Some((now, EVERY)), ..Self::default() };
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

    /// Whether it was wanted and is on its way, or is about to be, without a last word that it does not come.
    pub fn is_awaited(&self) -> bool {
        self.trouble().is_none() && (self.is_asked || self.is_retrying || self.retries > 0)
    }

    /// Why the user has no newer list, once nothing tries by itself any more; and whether it is asked for again.
    pub fn trouble(&self) -> Option<(ListFailure, bool)> {
        self.failure.filter(|_| !self.is_retrying).map(|why| (why, self.is_asked))
    }

    /// Why there is no newer list than the one of `since`, where that is worth a word: the user asked for one, this
    /// build cannot read it, or the one there is has become old. Not while it is asked for again.
    pub fn outdated(&self, since: UtcTimestamp, now: UtcTimestamp) -> Option<ListFailure> {
        let (why, _) = self.trouble().filter(|(_, is_asking)| !is_asking)?;
        let is_old = now.epoch_millis().saturating_sub(since.epoch_millis()) >= OLD_AFTER_MILLIS;
        (self.is_by_hand || why == ListFailure::NeedsUpdate || is_old).then_some(why)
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
    fn the_list_of_today_is_used_without_a_word_unless_the_user_asked_for_a_newer_one() {
        let hour = |hour: i64| UtcTimestamp::from_epoch_millis(hour * 3_600_000);
        let mut list = ListRefresh::default();
        list.came(at(0));
        assert!(list.is_due(at(1_800)));
        list.failed(at(1_801), ListFailure::Network, true);
        assert_eq!(list.outdated(hour(0), hour(23)), None);
        assert_eq!(list.outdated(hour(0), hour(24)), Some(ListFailure::Network), "it is a day old");

        list.ask(at(1_900));
        assert!(list.is_due(at(1_900)));
        assert_eq!(list.outdated(hour(0), hour(24)), None, "it is on its way");
        list.failed(at(1_901), ListFailure::Server, true);
        assert_eq!(list.outdated(hour(0), hour(1)), Some(ListFailure::Server), "who asked is told");
        assert!(list.is_due(at(3_701)));
        list.failed(at(3_702), ListFailure::Server, true);
        assert_eq!(list.outdated(hour(0), hour(1)), None, "nobody asked for this one");

        assert!(list.is_due(at(5_502)));
        list.failed(at(5_503), ListFailure::NeedsUpdate, false);
        assert_eq!(list.outdated(hour(0), hour(1)), Some(ListFailure::NeedsUpdate), "no waiting mends that");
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
        // What an earlier run kept of it.
        let kept = |models: &[&str]| crate::KeptOffer::file(None, Some(&catalog_bytes(models)));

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
                bytes: kept(&["glm-5.3"]),
                written_at: Some(UtcTimestamp::from_epoch_millis(1_000)),
            })
            .unwrap();
        assert!(!late_stored.changed);

        let late_stored_models = service
            .handle(Event::StoredModelsRead {
                ticket: stored_models_e1,
                stored: Some(Box::new(StoredModels::of_catalogs(kept(&["glm-5.3"]).as_deref(), None))),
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

    #[test]
    fn own_service_forms_and_lists_agree_across_all_answer_orders() {
        use codepuppy_contracts::entities::EngineGeneration;
        use codepuppy_contracts::models::{EngineModelFacts, ModelId};
        use serde_json::Value;

        use crate::catalog_wire::ProviderProtocol;
        use crate::custom_providers::{
            CustomModelEntryV1, CustomProviderEntryV1, CustomProviderError, EndpointDraft, EndpointField, EndpointPart,
        };
        use crate::{AccountFacts, Command, ModelsService, RegistrationSource};

        #[derive(Clone, Copy, Debug)]
        enum AnswerOrder {
            Direct,
            EndpointsReadInterleaved,
            ListsFetchInterleaved,
            LateAnswersAfterCommit,
        }

        #[derive(Clone, Copy, Debug)]
        enum Scenario {
            OwnSaveOk,
            StoreFailed,
            KeyStoreLocked,
            CrashBetween,
            SecondWindowEditsSameService,
            ServiceDeletedMeanwhile,
            RefreshLate,
        }

        struct FixedSource;
        impl RegistrationSource for FixedSource {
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
        // What an earlier run kept of it.
        let kept = |models: &[&str]| crate::KeptOffer::file(None, Some(&catalog_bytes(models)));

        fn entry(name: &str, url: &str, models: &[(&str, bool)], has_credential: bool) -> CustomProviderEntryV1 {
            CustomProviderEntryV1 {
                provider_id: ProviderId::new("my-lab").unwrap(),
                display_name: name.to_owned(),
                protocol: ProviderProtocol::OpenAiCompatible,
                base_url: url.to_owned(),
                models: models
                    .iter()
                    .map(|(id, image_input)| CustomModelEntryV1 {
                        id: ModelId::new(*id).unwrap(),
                        image_input: *image_input,
                    })
                    .collect(),
                enabled: true,
                has_credential,
            }
        }

        const OLD_URL: &str = "https://lab.example.com/v1";
        const NEW_URL: &str = "https://moved.example.com/v1";
        const THIRD_URL: &str = "https://third.example.com/v1";

        let orders = [
            AnswerOrder::Direct,
            AnswerOrder::EndpointsReadInterleaved,
            AnswerOrder::ListsFetchInterleaved,
            AnswerOrder::LateAnswersAfterCommit,
        ];
        let scenarios = [
            Scenario::OwnSaveOk,
            Scenario::StoreFailed,
            Scenario::KeyStoreLocked,
            Scenario::CrashBetween,
            Scenario::SecondWindowEditsSameService,
            Scenario::ServiceDeletedMeanwhile,
            Scenario::RefreshLate,
        ];

        for order in orders {
            for scenario in scenarios {
                let e1 = AccountEpoch::new(1);
                let lab = ProviderId::new("my-lab").unwrap();
                let initial = entry("我的实验室", OLD_URL, &[("lab-large", false)], true);
                let initial_list = CustomProvidersV1::new(vec![initial.clone()]).unwrap();

                let mut service = ModelsService::new(Box::new(FixedSource), e1);
                service.configure_start(true, false, e1);
                service
                    .apply(Command::AccountFactsArrived(AccountFacts {
                        epoch: e1,
                        account: None,
                        logged_in: true,
                        account_usable: true,
                        verified: true,
                    }))
                    .unwrap();
                let restore = service.endpoints_restore_ticket();
                service
                    .handle(Event::CustomEndpointsRestored {
                        ticket: restore,
                        switches_off: None,
                        document: Ok(Some(initial_list.clone())),
                    })
                    .unwrap();
                let keyed = BTreeSet::from([(lab.clone(), OLD_URL.to_owned())]);
                service.sync_custom_credentials(&keyed);

                // Optional concurrent tickets minted before a save begins, delivered at the order's point.
                let pre_read = service.begin_endpoints_read().unwrap();
                let asked = service.handle(Event::AskForLists { epoch: e1, now: at(1) }).unwrap();
                let (pre_pf, pre_pr) = (asked.fetch_platform.unwrap(), asked.fetch_providers.unwrap());

                let interleave = |svc: &mut ModelsService, at_order: AnswerOrder| {
                    if matches!(
                        (order, at_order),
                        (AnswerOrder::EndpointsReadInterleaved, AnswerOrder::EndpointsReadInterleaved)
                    ) {
                        let out = svc
                            .handle(Event::CustomEndpointsRead {
                                ticket: pre_read,
                                document: Ok(Some(initial_list.clone())),
                            })
                            .unwrap();
                        assert!(!out.catalog_trouble_changed);
                    }
                    if matches!(
                        (order, at_order),
                        (AnswerOrder::ListsFetchInterleaved, AnswerOrder::ListsFetchInterleaved)
                    ) {
                        let p_out = svc
                            .handle(Event::PlatformCatalogFetched {
                                ticket: pre_pf,
                                now: at(2),
                                now_utc: UtcTimestamp::from_epoch_millis(2_000),
                                result: Ok(catalog_bytes(&["glm-5.3"])),
                            })
                            .unwrap();
                        assert!(!p_out.catalog_trouble_changed);
                        let b_out = svc
                            .handle(Event::ProvidersCatalogFetched {
                                ticket: pre_pr,
                                now: at(2),
                                result: Err(FetchFailure { failure: ListFailure::Network, is_passing: true }),
                            })
                            .unwrap();
                        assert!(!b_out.catalog_trouble_changed);
                    }
                };

                match scenario {
                    Scenario::OwnSaveOk => {
                        let mut d1 = EndpointDraft::over(Some(initial.clone()));
                        let mut d2 = EndpointDraft::over(Some(initial.clone()));
                        d1.record(EndpointField::Part(EndpointPart::BaseUrl), true);
                        d1.record(EndpointField::ApiKey, true);
                        let pressed_rev = d1.begin_save(1);

                        let (pending, move_from) =
                            service.plan_service_save(Some(&lab), lab.clone(), NEW_URL.to_owned(), true, &d1);
                        assert_eq!((pending.staged_key, pending.changed_key, move_from), (true, true, None));
                        // Pending pair is invisible before both stores commit.
                        assert_eq!(service.custom_service_state(&lab), Some((OLD_URL, true)));
                        assert!(service.begin_endpoints_read().is_none() && service.active_service_digests().is_none());

                        interleave(&mut service, AnswerOrder::EndpointsReadInterleaved);
                        interleave(&mut service, AnswerOrder::ListsFetchInterleaved);

                        let typed = entry("我的实验室", NEW_URL, &[("lab-large", false)], true);
                        let saved = initial_list.with_its_key(d1.read(), typed.clone()).unwrap();
                        let (settle_out, settlement) =
                            service.settle_service_save(pending.op, CustomSaveOutcome::Saved(saved.clone()));
                        assert!(!settle_out.changed && !settle_out.catalog_trouble_changed);
                        assert_eq!(
                            service.custom_service_state(&lab),
                            Some((OLD_URL, true)),
                            "still unseen before key commit"
                        );
                        assert_eq!(
                            settlement,
                            ServiceKeySettlement::Commit {
                                op: pending.op,
                                replaced_address: Some(OLD_URL.to_owned()),
                                saved: saved.clone(),
                                changed_key: true,
                            }
                        );

                        let committed = service.handle(Event::ServicePairCommitted { saved }).unwrap();
                        assert!(committed.changed && !committed.catalog_trouble_changed);
                        service.sync_custom_credentials(&BTreeSet::from([(lab.clone(), NEW_URL.to_owned())]));
                        if matches!(order, AnswerOrder::LateAnswersAfterCommit) {
                            let late = service
                                .handle(Event::CustomEndpointsRead {
                                    ticket: pre_read,
                                    document: Ok(Some(initial_list.clone())),
                                })
                                .unwrap();
                            assert!(!late.changed, "pre-save read never rolls back committed service");
                        }

                        d1.end_save(1);
                        assert_eq!(d1.commit_own_save(&typed, pressed_rev), [true; 5]);
                        assert_eq!(d2.follow_external(&typed), Some([true; 5]));
                        d2.note_key_changed();
                        assert_eq!(d2.read().unwrap().base_url, NEW_URL);
                        assert!(!d2.typed_address_before_key_change(NEW_URL, NEW_URL));
                        assert_eq!(
                            service.active_service_digests(),
                            Some(std::collections::BTreeMap::from([(
                                (lab.clone(), NEW_URL.to_owned()),
                                typed.pair_digest()
                            )]))
                        );

                        // Toggling off disables usable models without catalog trouble.
                        let before = service.toggle_custom(lab.clone(), false).unwrap();
                        assert_eq!(before, Some(BTreeSet::new()));
                        assert_eq!(service.snapshot().custom_providers.as_ref().unwrap().usable().count(), 0);
                    }
                    Scenario::StoreFailed => {
                        let mut d1 = EndpointDraft::over(Some(initial.clone()));
                        let d2 = EndpointDraft::over(Some(initial.clone()));
                        d1.record(EndpointField::Part(EndpointPart::BaseUrl), true);
                        d1.record(EndpointField::ApiKey, true);
                        let _ = d1.begin_save(1);

                        let (pending, _) =
                            service.plan_service_save(Some(&lab), lab.clone(), NEW_URL.to_owned(), true, &d1);
                        interleave(&mut service, AnswerOrder::EndpointsReadInterleaved);
                        interleave(&mut service, AnswerOrder::ListsFetchInterleaved);

                        let (out, settlement) =
                            service.settle_service_save(pending.op, CustomSaveOutcome::DefiniteFailure);
                        assert!(out.changed && !out.catalog_trouble_changed);
                        assert_eq!(settlement, ServiceKeySettlement::Abort { op: pending.op });
                        d1.end_save(1);
                        assert_eq!(d1.follow_external(&initial), Some([true, true, false, true, true]));
                        assert_eq!(d2.read().unwrap().base_url, OLD_URL);
                        assert_eq!(service.custom_service_state(&lab), Some((OLD_URL, true)));
                        assert_eq!(
                            service.active_service_digests(),
                            Some(std::collections::BTreeMap::from([(
                                (lab, OLD_URL.to_owned()),
                                initial.pair_digest()
                            )]))
                        );
                    }
                    Scenario::KeyStoreLocked => {
                        let mut d1 = EndpointDraft::over(Some(initial.clone()));
                        let d2 = EndpointDraft::over(Some(initial.clone()));
                        d1.record(EndpointField::Part(EndpointPart::BaseUrl), true);

                        for has_typed_key in [false, true] {
                            if has_typed_key {
                                d1.record(EndpointField::ApiKey, true);
                            }
                            let _ = d1.begin_save(1);
                            let (pending, move_from) = service.plan_service_save(
                                Some(&lab),
                                lab.clone(),
                                NEW_URL.to_owned(),
                                has_typed_key,
                                &d1,
                            );
                            let expected_move = (!has_typed_key).then(|| (lab.clone(), OLD_URL.to_owned()));
                            assert_eq!(
                                (pending.staged_key, pending.changed_key, move_from),
                                (true, has_typed_key, expected_move),
                                "{order:?} typed_key={has_typed_key}"
                            );
                            interleave(&mut service, AnswerOrder::EndpointsReadInterleaved);
                            interleave(&mut service, AnswerOrder::ListsFetchInterleaved);

                            let aborted = service.abort_unwritten_service_save(pending.op);
                            assert_eq!(aborted, ServiceKeySettlement::Abort { op: pending.op });
                            d1.end_save(1);
                        }
                        assert_eq!(service.custom_service_state(&lab), Some((OLD_URL, true)));
                        assert_eq!(d2.read().unwrap().base_url, OLD_URL);
                        assert_eq!(
                            service.active_service_digests(),
                            Some(std::collections::BTreeMap::from([(
                                (lab, OLD_URL.to_owned()),
                                initial.pair_digest()
                            )]))
                        );
                    }
                    Scenario::CrashBetween => {
                        let target_url = match order {
                            AnswerOrder::Direct | AnswerOrder::ListsFetchInterleaved => NEW_URL,
                            AnswerOrder::EndpointsReadInterleaved | AnswerOrder::LateAnswersAfterCommit => OLD_URL,
                        };
                        let mut d1 = EndpointDraft::over(Some(initial.clone()));
                        d1.record(EndpointField::Part(EndpointPart::BaseUrl), target_url != OLD_URL);
                        d1.record(EndpointField::Part(EndpointPart::Models), true);
                        d1.record(EndpointField::ApiKey, true);
                        let _ = d1.begin_save(1);

                        let (pending, _) =
                            service.plan_service_save(Some(&lab), lab.clone(), target_url.to_owned(), true, &d1);
                        assert!(pending.staged_key);
                        interleave(&mut service, AnswerOrder::EndpointsReadInterleaved);
                        // Before endpoint write/commit, active state remains the old pair.
                        assert_eq!(service.custom_service_state(&lab), Some((OLD_URL, true)));
                        assert_eq!(
                            service.snapshot().custom_providers.as_ref().unwrap().entries()[0].models[0].id.as_str(),
                            "lab-large"
                        );

                        // Cold restart restores only the committed endpoint digest, so orphan staged keys reconcile out.
                        let mut restarted = ModelsService::new(Box::new(FixedSource), e1);
                        let ticket = restarted.endpoints_restore_ticket();
                        restarted
                            .handle(Event::CustomEndpointsRestored {
                                ticket,
                                switches_off: None,
                                document: Ok(Some(initial_list.clone())),
                            })
                            .unwrap();
                        assert_eq!(restarted.custom_service_state(&lab), Some((OLD_URL, true)));
                        assert_eq!(
                            restarted.active_service_digests(),
                            Some(std::collections::BTreeMap::from([(
                                (lab, OLD_URL.to_owned()),
                                initial.pair_digest()
                            )]))
                        );
                    }
                    Scenario::SecondWindowEditsSameService => {
                        let mut d1 = EndpointDraft::over(Some(initial.clone()));
                        d1.record(EndpointField::Part(EndpointPart::Name), true);
                        d1.record(EndpointField::Part(EndpointPart::Images), true);

                        let mut d2 = EndpointDraft::over(Some(initial.clone()));
                        d2.record(EndpointField::Part(EndpointPart::Name), true);
                        d2.record(EndpointField::Part(EndpointPart::BaseUrl), true);
                        d2.record(EndpointField::Part(EndpointPart::Models), true);
                        d2.record(EndpointField::ApiKey, true);
                        let _ = d2.begin_save(2);

                        let (p2, _) = service.plan_service_save(Some(&lab), lab.clone(), NEW_URL.to_owned(), true, &d2);
                        interleave(&mut service, AnswerOrder::EndpointsReadInterleaved);
                        interleave(&mut service, AnswerOrder::ListsFetchInterleaved);

                        let typed2 = entry("二窗实验室", NEW_URL, &[("lab-large", false), ("lab-small", false)], true);
                        let saved2 = initial_list.with_its_key(d2.read(), typed2.clone()).unwrap();
                        let (_, s2) = service.settle_service_save(p2.op, CustomSaveOutcome::Saved(saved2.clone()));
                        assert!(matches!(s2, ServiceKeySettlement::Commit { changed_key: true, .. }));
                        let committed2 = service.handle(Event::ServicePairCommitted { saved: saved2.clone() }).unwrap();
                        assert!(committed2.changed && !committed2.catalog_trouble_changed);
                        d2.end_save(2);

                        // d1 keeps touched Name & Images, adopts untouched BaseUrl & Models, and records key change.
                        assert_eq!(d1.follow_external(&typed2), Some([false, true, true, true, false]));
                        d1.note_key_changed();
                        assert_eq!(d1.read().unwrap().base_url, NEW_URL);

                        // Blank key after seeing NEW_URL: d1 types THIRD_URL; key move is authorized!
                        d1.record(EndpointField::Part(EndpointPart::BaseUrl), true);
                        let _ = d1.begin_save(3);
                        let (p3a, move3a) =
                            service.plan_service_save(Some(&lab), lab.clone(), THIRD_URL.to_owned(), false, &d1);
                        assert_eq!(
                            (p3a.staged_key, p3a.changed_key, move3a),
                            (true, false, Some((lab.clone(), NEW_URL.to_owned())))
                        );
                        let typed1_third =
                            entry("我的实验室二号", THIRD_URL, &[("lab-large", true), ("lab-small", false)], true);
                        let Err(CustomProviderError::Changed(clash)) = saved2.with(d1.read(), typed1_third.clone())
                        else {
                            panic!("expected 3-way Name clash");
                        };
                        assert_eq!(clash.parts, vec![EndpointPart::Name]);
                        assert_eq!(clash.stored.as_ref().unwrap().display_name, "二窗实验室");
                        let (_, abort3a) = service.settle_service_save(
                            p3a.op,
                            CustomSaveOutcome::Refused(
                                CustomProviderError::Changed(clash.clone()),
                                Some(saved2.clone()),
                            ),
                        );
                        assert_eq!(abort3a, ServiceKeySettlement::Abort { op: p3a.op });
                        d1.end_save(3);

                        // Confirming over clash.stored moves the key to THIRD_URL.
                        d1.set_read(clash.stored);
                        let _ = d1.begin_save(4);
                        let (p3b, move3b) =
                            service.plan_service_save(Some(&lab), lab.clone(), THIRD_URL.to_owned(), false, &d1);
                        assert_eq!(move3b, Some((lab.clone(), NEW_URL.to_owned())));
                        let saved3 = saved2.with(d1.read(), typed1_third.clone()).unwrap();
                        let (_, commit3b) =
                            service.settle_service_save(p3b.op, CustomSaveOutcome::Saved(saved3.clone()));
                        assert_eq!(
                            commit3b,
                            ServiceKeySettlement::Commit {
                                op: p3b.op,
                                replaced_address: Some(NEW_URL.to_owned()),
                                saved: saved3.clone(),
                                changed_key: false,
                            }
                        );
                        service.handle(Event::ServicePairCommitted { saved: saved3 }).unwrap();
                        assert_eq!(service.custom_service_state(&lab), Some((THIRD_URL, true)));
                    }
                    Scenario::ServiceDeletedMeanwhile => {
                        let mut d1 = EndpointDraft::over(Some(initial.clone()));
                        d1.record(EndpointField::Part(EndpointPart::Models), true);
                        d1.record(EndpointField::ApiKey, true);

                        let empty = CustomProvidersV1::default();
                        service
                            .handle(Event::CustomSaveSettled { outcome: CustomSaveOutcome::Saved(empty.clone()) })
                            .unwrap();
                        assert!(service.snapshot().custom_providers.as_ref().unwrap().entries().is_empty());

                        let _ = d1.begin_save(1);
                        let (pending, _) =
                            service.plan_service_save(Some(&lab), lab.clone(), OLD_URL.to_owned(), true, &d1);
                        interleave(&mut service, AnswerOrder::EndpointsReadInterleaved);
                        interleave(&mut service, AnswerOrder::ListsFetchInterleaved);

                        let typed = entry("我的实验室", OLD_URL, &[("lab-next", false)], true);
                        let Err(CustomProviderError::Changed(clash)) = empty.with_its_key(d1.read(), typed) else {
                            panic!("expected deleted-service clash");
                        };
                        assert_eq!((clash.stored.clone(), clash.parts.clone()), (None, Vec::new()));
                        let (_, settlement) = service.settle_service_save(
                            pending.op,
                            CustomSaveOutcome::Refused(CustomProviderError::Changed(clash), Some(empty)),
                        );
                        assert_eq!(settlement, ServiceKeySettlement::Abort { op: pending.op });
                        d1.end_save(1);
                        d1.set_read(None);
                        assert!(d1.read().is_none());
                        assert_eq!(service.active_service_digests(), Some(std::collections::BTreeMap::new()));
                    }
                    Scenario::RefreshLate => {
                        let stale_fetch = service.ensure_platform_ticket(e1);
                        let stale_provider = ProviderFetchTicket { seq: 999 };
                        let stale_reg = RegistrationTicket { epoch: e1, seen: 0 };
                        let stale_read = service.begin_endpoints_read().unwrap();
                        let stale_stored_cat = service.stored_catalog_ticket();
                        let stale_stored_models = service.stored_models_ticket();

                        let e2 = AccountEpoch::new(2);
                        service.apply(Command::AccountChanged(e2)).unwrap();
                        service
                            .apply(Command::AccountFactsArrived(AccountFacts {
                                epoch: e2,
                                account: None,
                                logged_in: true,
                                account_usable: true,
                                verified: true,
                            }))
                            .unwrap();
                        let applied = service
                            .handle(Event::PlatformCatalogApplied { bytes: catalog_bytes(&["qwen4-max"]) })
                            .unwrap();
                        assert_eq!(applied.keep_platform_bytes, kept(&["qwen4-max"]));

                        let mut d1 = EndpointDraft::over(Some(initial.clone()));
                        d1.record(EndpointField::Part(EndpointPart::BaseUrl), true);
                        d1.record(EndpointField::ApiKey, true);
                        let pressed = d1.begin_save(1);
                        let (pending, _) =
                            service.plan_service_save(Some(&lab), lab.clone(), NEW_URL.to_owned(), true, &d1);
                        interleave(&mut service, AnswerOrder::ListsFetchInterleaved);
                        let typed = entry("我的实验室", NEW_URL, &[("lab-large", false)], true);
                        let saved = initial_list.with_its_key(d1.read(), typed.clone()).unwrap();
                        let (_, settlement) =
                            service.settle_service_save(pending.op, CustomSaveOutcome::Saved(saved.clone()));
                        assert!(matches!(settlement, ServiceKeySettlement::Commit { .. }));
                        service.handle(Event::ServicePairCommitted { saved }).unwrap();
                        d1.end_save(1);
                        d1.commit_own_save(&typed, pressed);

                        let mut reopened = EndpointDraft::over(Some(typed));
                        for late in [
                            Event::StoredPlatformCatalogRead {
                                ticket: stale_stored_cat,
                                bytes: kept(&["glm-5.3"]),
                                written_at: Some(UtcTimestamp::from_epoch_millis(1_000)),
                            },
                            Event::StoredModelsRead {
                                ticket: stale_stored_models,
                                stored: Some(Box::new(StoredModels::of_catalogs(kept(&["glm-5.3"]).as_deref(), None))),
                                last_used: None,
                            },
                            Event::PlatformCatalogFetched {
                                ticket: stale_fetch,
                                now: at(9),
                                now_utc: UtcTimestamp::from_epoch_millis(9_000),
                                result: Ok(catalog_bytes(&["glm-5.3"])),
                            },
                            Event::ProvidersCatalogFetched {
                                ticket: stale_provider,
                                now: at(9),
                                result: Err(FetchFailure { failure: ListFailure::Network, is_passing: false }),
                            },
                            Event::RegistrationRead {
                                ticket: stale_reg,
                                current_seen: 0,
                                found: Err(CatalogError::Unavailable),
                            },
                            Event::CustomEndpointsRead { ticket: stale_read, document: Ok(Some(initial_list)) },
                        ] {
                            let out = service.handle(late).unwrap();
                            assert!(
                                !out.changed && out.keep_platform_bytes.is_none() && out.follow_custom.is_none(),
                                "{order:?} late refresh must change nothing"
                            );
                        }
                        if let Some(now) = service.snapshot().custom_providers.as_ref().and_then(|l| l.get(&lab)) {
                            reopened.follow_external(now);
                        }
                        let ids: Vec<&str> = service
                            .catalog_facts()
                            .catalog
                            .as_ref()
                            .unwrap()
                            .platform_models
                            .iter()
                            .map(|m| m.id.as_str())
                            .collect();
                        assert_eq!(ids, ["qwen4-max"]);
                        assert_eq!(service.custom_service_state(&lab), Some((NEW_URL, true)));
                        assert_eq!(reopened.read().unwrap().base_url, NEW_URL);
                    }
                }
            }
        }
    }
}
