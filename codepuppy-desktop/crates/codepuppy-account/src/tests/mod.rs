//! Unit tests of the account domain. Deterministic: time comes only from `ManualClock`, and
//! storage is an in-memory recorder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod claims;
mod credentials;
mod environments;
mod overview;
mod renewal;
mod service;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Mutex};

use codepuppy_contracts::entities::{AccountEpoch, AccountId};
use codepuppy_contracts::ports::{ClockPort, ManualClock, MonotonicInstant};
use codepuppy_contracts::primitives::{MutationFailure, Redacted, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;

use crate::claims::AccountIdentity;
use crate::credentials::{AccessToken, IssuedCredentials, PlatformPurposeScope};
use crate::environments::{
    DiscoveredEndpoints, Edition, EndpointKey, EndpointSpec, EnvironmentSpec, EnvironmentTier, EnvironmentsV1,
    RegionRoutingSpec, RegistryPolicy, RelaySpec, RouteMode,
};
use crate::service::{AccountService, PkceCallback, SignInGrant};
use crate::{CredentialRecord, CredentialSlot, Persisted, Ports};

/// Wall-clock start of every test, in epoch milliseconds.
pub(crate) const T0: i64 = 1_800_000_000_000;
/// RFC 7636 appendix B example verifier (43 characters).
pub(crate) const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

pub(crate) fn secret(value: &str) -> Redacted<String> {
    Redacted::new(String::from(value))
}

pub(crate) fn at(millis_after_t0: i64) -> UtcTimestamp {
    UtcTimestamp::from_epoch_millis(T0 + millis_after_t0)
}

pub(crate) fn account(value: &str) -> AccountId {
    AccountId::new(value).unwrap()
}

/// A complete bundle issued at `T0` whose raw values all start with `tag` so leaks are easy to spot.
pub(crate) fn issued(tag: &str, expires_at: UtcTimestamp, archive: bool) -> IssuedCredentials {
    let platform: BTreeMap<_, _> = PlatformPurposeScope::ROUTE_BUNDLE
        .into_iter()
        .map(|scope| (scope, AccessToken::new(secret(&format!("{tag}-{}", scope.wire())), expires_at).unwrap()))
        .collect();
    IssuedCredentials {
        issued_at: at(0),
        platform,
        archive: archive.then(|| AccessToken::new(secret(&format!("{tag}-archive")), expires_at).unwrap()),
        refresh_token: secret(&format!("{tag}-refresh")),
    }
}

pub(crate) fn identity(tag: &str) -> AccountIdentity {
    AccountIdentity {
        account_id: account(&format!("acct_{tag}")),
        display_name: format!("User {tag}"),
        masked_phone_or_email: String::from("138****1234"),
    }
}

pub(crate) const STAGING: EnvironmentSpec<'static> = EnvironmentSpec {
    issuer: "https://staging-issuer.test",
    direct: EndpointSpec {
        web: "https://staging-web.test",
        platform: "https://staging-gateway.test",
        account: "https://staging-account.test",
        cloud: "https://staging-cloud.test",
        mcp: "https://staging-cloud.test/mcp",
    },
    relay: Some(RelaySpec {
        platform: "https://staging-gateway-relay.test",
        cloud: "https://staging-cloud-relay.test",
        mcp: "https://staging-cloud-relay.test/mcp",
    }),
    route_mode_cn: RouteMode::Relay,
    route_mode_intl: RouteMode::Direct,
    service_account: "https://staging-account-edge.test",
};

pub(crate) const DEV: EnvironmentSpec<'static> = EnvironmentSpec {
    issuer: "http://127.0.0.1:4100",
    direct: EndpointSpec {
        web: "http://localhost:4101",
        platform: "http://127.0.0.1:4102",
        account: "http://127.0.0.1:4103",
        cloud: "http://127.0.0.1:4104",
        mcp: "http://127.0.0.1:4104/mcp",
    },
    relay: None,
    route_mode_cn: RouteMode::Direct,
    route_mode_intl: RouteMode::Direct,
    service_account: "http://127.0.0.1:4105",
};

/// Staging and dev registered next to nothing else, under the production policy.
pub(crate) fn test_registry() -> EnvironmentsV1 {
    EnvironmentsV1::new(
        RegionRoutingSpec { dial_code_editions: &[("86", Edition::Cn)], other_edition: Edition::Intl },
        &[(EnvironmentTier::Staging, STAGING), (EnvironmentTier::Dev, DEV)],
        RegistryPolicy::Production,
    )
    .unwrap()
}

/// One durable write the fake store saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StoreEvent {
    Stored {
        slot: CredentialSlot,
        epoch: Option<AccountEpoch>,
        refresh: Option<String>,
    },
    Cleared(CredentialSlot),
    /// A stored sign-in of an epoch before this one is over.
    NotedOver(AccountEpoch),
    /// The platform endpoint of a kept discovery.
    Discovery(String),
}

#[derive(Default)]
pub(crate) struct FakeStore {
    events: Mutex<Vec<StoreEvent>>,
    failure: Mutex<Option<MutationFailure<StorageFailure>>>,
    /// Nothing can be removed.
    keeps: AtomicBool,
    /// The next write stands in the store until another thread comes here too.
    meets: Mutex<Option<Arc<Barrier>>>,
}

impl FakeStore {
    pub(crate) fn events(&self) -> Vec<StoreEvent> {
        self.events.lock().unwrap().clone()
    }

    pub(crate) fn fail_with(&self, failure: Option<MutationFailure<StorageFailure>>) {
        *self.failure.lock().unwrap() = failure;
    }

    pub(crate) fn keep(&self, keeps: bool) {
        self.keeps.store(keeps, Ordering::SeqCst);
    }

    pub(crate) fn meet(&self, other: &Arc<Barrier>) {
        *self.meets.lock().unwrap() = Some(Arc::clone(other));
    }

    fn outcome(&self) -> Persisted {
        match self.failure.lock().unwrap().clone() {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }
}

impl Ports for Arc<FakeStore> {
    fn store(&self, record: CredentialRecord<'_>) -> Persisted {
        let (epoch, refresh) = match record {
            CredentialRecord::Auth { epoch, table, .. } => {
                (Some(epoch), table.refresh_token().map(|token| token.expose_secret().clone()))
            }
            CredentialRecord::Pkce(_) | CredentialRecord::ByokKeys(_) => (None, None),
        };
        let other = self.meets.lock().unwrap().take();
        other.map(|other| other.wait());
        let outcome = self.outcome();
        if outcome.is_ok() {
            self.events.lock().unwrap().push(StoreEvent::Stored { slot: record.slot(), epoch, refresh });
        }
        outcome
    }

    fn clear(&self, slot: CredentialSlot) -> Persisted {
        if self.keeps.load(Ordering::SeqCst) {
            return Err(MutationFailure::definite(StorageFailure::PermissionDenied));
        }
        self.events.lock().unwrap().push(StoreEvent::Cleared(slot));
        Ok(())
    }

    fn note_sign_in_over(&self, epoch: AccountEpoch) -> Persisted {
        let outcome = self.outcome();
        if outcome.is_ok() {
            self.events.lock().unwrap().push(StoreEvent::NotedOver(epoch));
        }
        outcome
    }

    fn store_discovery(&self, discovery: &DiscoveredEndpoints) -> Persisted {
        let platform = discovery.get(EndpointKey::Platform).map(|url| url.as_str().to_owned()).unwrap_or_default();
        self.events.lock().unwrap().push(StoreEvent::Discovery(platform));
        self.outcome()
    }
}

pub(crate) struct SharedClock(pub(crate) Arc<ManualClock>);

impl ClockPort for SharedClock {
    fn now_utc(&self) -> UtcTimestamp {
        self.0.now_utc()
    }

    fn monotonic(&self) -> MonotonicInstant {
        self.0.monotonic()
    }
}

pub(crate) struct Harness {
    pub(crate) service: AccountService,
    pub(crate) store: Arc<FakeStore>,
    pub(crate) clock: Arc<ManualClock>,
}

pub(crate) fn harness() -> Harness {
    let store = Arc::new(FakeStore::default());
    let clock = Arc::new(ManualClock::starting_at(at(0)));
    let service = AccountService::new(
        Box::new(Arc::clone(&store)),
        Box::new(SharedClock(Arc::clone(&clock))),
        test_registry(),
        EnvironmentTier::Staging,
        AccountEpoch::new(0),
    );
    Harness { service, store, clock }
}

impl Harness {
    /// Runs the whole browser sign-in for `tag` and returns the new epoch.
    pub(crate) fn sign_in(&self, tag: &str, grant_edition: Option<Edition>) -> AccountEpoch {
        let nonce = format!("nonce-{tag}");
        self.service.begin_pkce_sign_in(nonce.clone(), secret(VERIFIER), Some(600_000)).unwrap();
        let exchange =
            self.service.accept_pkce_callback(PkceCallback { state_nonce: nonce, code: secret("code") }).unwrap();
        let grant = SignInGrant {
            identity: identity(tag),
            edition: grant_edition,
            credentials: issued(tag, at(900_000), true),
            discovery: None,
        };
        self.service.complete_sign_in(exchange.expected_epoch, grant).unwrap().snapshot.epoch
    }
}

#[test]
fn the_snapshot_of_a_fresh_service_is_signed_out() {
    let h = harness();
    assert_eq!(h.service.snapshot(), crate::Snapshot::signed_out(AccountEpoch::new(0)));
}
