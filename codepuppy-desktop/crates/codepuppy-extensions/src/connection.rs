//! A connector's authorization (writer `mcp-governance`): what the user connected, for which
//! components, and until when. It is a fact of the ledger's `connections` rows, apart from whether
//! an instance of the connector runs (ADR-059#runtime), and it outlives the package that uses it.
//!
//! The stored shape is `codepuppy.connection-record.v1` of the desktop client
//! (`packages/ui-mac/src/shared/package-codepuppy-connection.ts`): an unknown field is refused and
//! there is none for a credential, so neither side can put one into the ledger.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{CanonicalDirectory, InstallScope, PackageId};
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::definition::{ConnectorDefinition, ConnectorEndpoint, ConnectorNeeds, LoginNeed};
use crate::encoding::{format_iso_utc, parse_iso_utc};
use crate::key::PackageKey;
use crate::settings::name_of;
use crate::sign_in::{SignInCourse, SignInFailure, SignInFault};

const SCHEMA: &str = "codepuppy.connection-record.v1";
const MAX_LABEL: usize = 120;

/// Whether the authorization of a record still stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionState {
    Ready,
    Disconnected,
}

/// Why a connection record was not taken; names the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the connection record's {0} is not valid")]
pub struct ConnectionRefusal(pub &'static str);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordWire {
    schema: String,
    connection_id: String,
    handler_id: String,
    service_id: String,
    account_label: String,
    reuse_key: String,
    state: ConnectionState,
    package_bindings: Vec<String>,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    expires_at: Option<String>,
}

/// What an authorizer connected. It names the account and never carries the credential, which stays
/// where the authorizer keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizedAccount {
    /// Which authorizer answers for the connection (`mcp-oauth`, …).
    pub handler_id: String,
    pub service_id: String,
    /// What the user recognizes the account by.
    pub account_label: String,
    /// Two authorizations of the same account at the same service share it.
    pub reuse_key: String,
    pub expires_at: Option<UtcTimestamp>,
}

/// What a sign-in of the user came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedIn {
    pub account: AuthorizedAccount,
    /// The service confirmed that it took back what they were signed in with before, or that was nothing.
    pub is_confirmed: bool,
}

/// A connector the user can have an account with the service of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ConnectorOf {
    /// The one with the id `entry` in the definition of a package, at the service of `login`.
    Package { package: PackageKey, entry: String, login: LoginNeed },
    /// The one they wrote into the configuration under this name, as it is `written`. What it signs in with stands there
    /// or is up to its service: the engine alone goes by it, and nobody changes any of it.
    Written { name: String, written: Sha256Digest },
}

impl ConnectorOf {
    /// The `connector` of `package`, at the service it signs in with as it is set up now. `None` where that is none.
    pub fn in_package(package: &PackageKey, connector: &ConnectorDefinition) -> Option<Self> {
        let login = sign_in_of(connector)?;
        Some(Self::Package { package: package.clone(), entry: connector.entry_id.clone(), login })
    }
}

/// What is asked of the account with one connector: the sign-in its definition requires, another one, or the way out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizationRequest {
    pub of: ConnectorOf,
    /// What the engine calls the connector.
    pub name: String,
    /// The project its package is installed for; `None` for one that is for everybody. Of two that are called the
    /// same it says which.
    pub project: Option<CanonicalDirectory>,
    pub connector: String,
}

impl AuthorizationRequest {
    /// What an account with its service is kept by.
    pub fn service_id(&self) -> &str {
        if let ConnectorOf::Package { login, .. } = &self.of { &login.service_id } else { &self.name }
    }
}

/// Why nothing was authorized.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AuthorizationFailure {
    /// The user gave it up, or nothing can come of it any more.
    #[error("the user did not finish the authorization")]
    Cancelled,
    /// What goes by the name of the connector by now is not the one that was meant, and was asked nothing.
    #[error("the connector is not the one this was asked of any more")]
    Gone,
    #[error(transparent)]
    Failed(#[from] SignInFailure),
}

impl From<SignInFault> for AuthorizationFailure {
    fn from(fault: SignInFault) -> Self {
        Self::Failed(SignInFailure::new(fault))
    }
}

/// Has the user sign in with the services of connectors, one at a time, and keeps the credential each gives them.
/// Nothing of it runs in a frame.
pub trait ConnectorAuthorizerPort: Send + Sync {
    /// The turn of a sign-in the user just asked for. One of an earlier turn ends as cancelled, so that a page the user
    /// closed holds nothing up.
    fn take_turn(&self) -> u64;

    /// The sign-in of this turn, which waits for the user. It says in `course` how it goes, and does what they want of it
    /// there.
    fn authorize_in_turn(
        &self,
        turn: u64,
        request: &AuthorizationRequest,
        course: &SignInCourse,
    ) -> Result<SignedIn, AuthorizationFailure>;

    /// Takes back what the user signed in with to the connector of `request`: its service is told, and nothing of it is
    /// kept. The connector asks for a sign-in after that. An error when something of it is still there, or nobody knows.
    /// Returns whether the service confirmed that it took everything back. Whoever goes by its name may be another by the
    /// time an engine is asked: it is [`Gone`](AuthorizationFailure::Gone) then, and nothing is touched, where `is_still`
    /// says no right before.
    fn sign_out(
        &self,
        request: &AuthorizationRequest,
        is_still: &dyn Fn() -> bool,
    ) -> Result<bool, AuthorizationFailure>;
}

/// One connector authorization as the ledger stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionRecordV1 {
    id: String,
    account: AuthorizedAccount,
    state: ConnectionState,
    /// Entry ids of the components that use it, sorted.
    components: Vec<String>,
    created_at: UtcTimestamp,
    updated_at: UtcTimestamp,
}

fn matches_text(text: &str, max: usize, first: impl Fn(u8) -> bool, rest: impl Fn(u8) -> bool) -> bool {
    let bytes = text.as_bytes();
    bytes.len() <= max && bytes.first().is_some_and(|byte| first(*byte)) && bytes.iter().all(|byte| rest(*byte))
}

fn is_name(text: &str) -> bool {
    let lower = |byte: u8| byte.is_ascii_lowercase();
    matches_text(text, 64, lower, |byte| lower(byte) || byte.is_ascii_digit() || byte == b'-')
}

fn is_reuse_key(text: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_alphanumeric();
    matches_text(text, 128, word, |byte| word(byte) || b"._:-".contains(&byte))
}

fn is_connection_id(text: &str) -> bool {
    text.strip_prefix("c-").is_some_and(|hex| {
        hex.len() == 32 && hex.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// The id of the one connection a package has with an account of a service through one authorizer:
/// signing in again renews that record instead of leaving a second one beside it, and another
/// package that claims the same service is asked to sign in itself.
fn connection_id(account: &AuthorizedAccount, package: &PackageId, scope: &InstallScope) -> String {
    let AuthorizedAccount { handler_id, service_id, reuse_key, .. } = account;
    let scope = match scope {
        InstallScope::Global => "",
        InstallScope::Project { project_id } => project_id.as_str(),
    };
    // None of these can hold a line break.
    let identity = [handler_id.as_str(), service_id, reuse_key, package.as_str(), scope].join("\n");
    format!("c-{}", &Sha256Digest::hash_bytes(identity.as_bytes()).to_hex()[..32])
}

fn sorted(components: impl IntoIterator<Item = String>) -> Vec<String> {
    components.into_iter().collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

impl ConnectionRecordV1 {
    /// A ready record of `account` for `component` of the package installed in `scope`.
    pub fn ready(
        account: AuthorizedAccount,
        (package, scope): (&PackageId, &InstallScope),
        component: &str,
        at: UtcTimestamp,
    ) -> Result<Self, ConnectionRefusal> {
        let record = Self {
            id: connection_id(&account, package, scope),
            account,
            state: ConnectionState::Ready,
            components: vec![component.to_owned()],
            created_at: at,
            updated_at: at,
        };
        record.check()?;
        Ok(record)
    }

    /// The same connection authorized again: it keeps when it was made and what else uses it.
    #[must_use]
    pub fn renewing(mut self, previous: &Self) -> Self {
        if previous.id == self.id {
            self.created_at = previous.created_at;
            self.components = sorted(self.components.into_iter().chain(previous.components.iter().cloned()));
        }
        self
    }

    /// The same connection once the user signed out with `component`. What else uses it keeps it.
    #[must_use]
    fn without(mut self, component: &str, at: UtcTimestamp) -> Self {
        self.components.retain(|bound| bound != component);
        if self.components.is_empty() {
            self.state = ConnectionState::Disconnected;
        }
        self.updated_at = at;
        self
    }

    fn check(&self) -> Result<(), ConnectionRefusal> {
        let AuthorizedAccount { handler_id, service_id, account_label, reuse_key, .. } = &self.account;
        let label = account_label.trim();
        let unique = sorted(self.components.iter().cloned()) == self.components;
        for (holds, field) in [
            (is_connection_id(&self.id), "connectionId"),
            (is_name(handler_id), "handlerId"),
            (is_name(service_id), "serviceId"),
            (!label.is_empty() && account_label.chars().count() <= MAX_LABEL, "accountLabel"),
            (is_reuse_key(reuse_key), "reuseKey"),
            (unique && self.components.iter().all(|id| !id.trim().is_empty()), "packageBindings"),
        ] {
            if !holds {
                return Err(ConnectionRefusal(field));
            }
        }
        Ok(())
    }

    /// Reads a stored record. One with an unknown field or another shape is refused as a whole.
    pub fn read(json: &str) -> Result<Self, ConnectionRefusal> {
        let wire: RecordWire = serde_json::from_str(json).map_err(|_| ConnectionRefusal("shape"))?;
        if wire.schema != SCHEMA {
            return Err(ConnectionRefusal("schema"));
        }
        let time = |text: &str, field| parse_iso_utc(text).ok_or(ConnectionRefusal(field));
        let record = Self {
            id: wire.connection_id,
            account: AuthorizedAccount {
                handler_id: wire.handler_id,
                service_id: wire.service_id,
                account_label: wire.account_label,
                reuse_key: wire.reuse_key,
                expires_at: wire.expires_at.as_deref().map(|text| time(text, "expiresAt")).transpose()?,
            },
            state: wire.state,
            components: wire.package_bindings,
            created_at: time(&wire.created_at, "createdAt")?,
            updated_at: time(&wire.updated_at, "updatedAt")?,
        };
        record.check()?;
        Ok(record)
    }

    /// The record as the ledger stores it.
    pub fn to_json(&self) -> String {
        let wire = RecordWire {
            schema: SCHEMA.to_owned(),
            connection_id: self.id.clone(),
            handler_id: self.account.handler_id.clone(),
            service_id: self.account.service_id.clone(),
            account_label: self.account.account_label.clone(),
            reuse_key: self.account.reuse_key.clone(),
            state: self.state,
            package_bindings: self.components.clone(),
            created_at: format_iso_utc(self.created_at),
            updated_at: format_iso_utc(self.updated_at),
            expires_at: self.account.expires_at.map(format_iso_utc),
        };
        // Strings and a closed enum always encode.
        serde_json::to_string(&wire).unwrap_or_default()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether the record was made for the package installed in `scope`, which it still says once
    /// the package was removed and the ledger row names none.
    pub fn was_made_for(&self, package: &PackageId, scope: &InstallScope) -> bool {
        self.id == connection_id(&self.account, package, scope)
    }

    pub const fn account(&self) -> &AuthorizedAccount {
        &self.account
    }

    pub const fn state(&self) -> ConnectionState {
        self.state
    }

    /// Whether the record authorizes `component` at the service `login` names, at `now`.
    pub fn authorizes(&self, component: &str, login: &LoginNeed, now: UtcTimestamp) -> bool {
        self.state == ConnectionState::Ready
            && self.account.service_id == login.service_id
            && self.account.expires_at.is_none_or(|expires| now < expires)
            && self.components.iter().any(|bound| bound == component)
    }
}

/// What the user is connected with to the connectors of all packages, as the ledger has it.
#[derive(Clone, Debug, Default)]
pub struct Connections(Vec<(Option<PackageKey>, ConnectionRecordV1)>);

impl Connections {
    /// Reads its `rows`, each with the installed package it names: none once that was removed. One that this build cannot
    /// read authorizes nothing, and stays in the ledger as it is.
    pub fn read(rows: impl IntoIterator<Item = (Option<PackageKey>, String)>) -> Self {
        let read = |(package, row): (Option<PackageKey>, String)| Some((package, ConnectionRecordV1::read(&row).ok()?));
        Self(rows.into_iter().filter_map(read).collect())
    }

    /// Those that were made for the package `key`, also from before it was removed and installed again.
    pub fn of(&self, key: &PackageKey) -> Vec<ConnectionRecordV1> {
        let own = |(package, record): &&(Option<PackageKey>, ConnectionRecordV1)| match package {
            Some(package) => package == key,
            None => record.was_made_for(&key.id, &key.scope),
        };
        self.0.iter().filter(own).map(|(_, record)| record.clone()).collect()
    }

    /// What is another of those of the package `key` once nobody is signed in with its `components` any more.
    pub(crate) fn without(&self, key: &PackageKey, components: &[&str], at: UtcTimestamp) -> Vec<ConnectionRecordV1> {
        let is_meant =
            |record: &ConnectionRecordV1| record.components.iter().any(|bound| components.contains(&bound.as_str()));
        let without = |record| components.iter().fold(record, |record: ConnectionRecordV1, of| record.without(of, at));
        self.of(key).into_iter().filter(is_meant).map(without).collect()
    }

    /// `record` as it takes the place of the one that is there of the same account.
    #[must_use]
    pub(crate) fn renewed(&self, record: ConnectionRecordV1) -> ConnectionRecordV1 {
        self.0.iter().fold(record, |record, (_, held)| record.renewing(held))
    }
}

/// What `connector` signs in with: the service its definition names or, where it announces none, the one at its
/// address, which may ask for a sign-in all the same.
pub fn sign_in_of(connector: &ConnectorDefinition) -> Option<LoginNeed> {
    connector.needs.login.clone().or_else(|| {
        let ConnectorEndpoint::Http { url: Some(server_url), .. } = &connector.endpoint else { return None };
        let digest = Sha256Digest::hash_bytes(server_url.as_bytes()).to_hex();
        Some(LoginNeed { service_id: format!("server-{}", &digest[..16]), server_url: server_url.clone() })
    })
}

/// Whether the user is signed in with the service of `connector` at `now`, by what they are `connected` with.
pub fn is_signed_in(connector: &ConnectorDefinition, connected: &[ConnectionRecordV1], now: UtcTimestamp) -> bool {
    let login = sign_in_of(connector);
    login.is_some_and(|login| connected.iter().any(|record| record.authorizes(&connector.entry_id, &login, now)))
}

/// What changes of what the user is `connected` with as they sign out of `component` at the service `login` names.
pub(crate) fn signed_out(
    connected: Vec<ConnectionRecordV1>,
    component: &str,
    login: &LoginNeed,
    at: UtcTimestamp,
) -> Vec<ConnectionRecordV1> {
    let is_meant = |record: &ConnectionRecordV1| {
        record.account.service_id == login.service_id && record.components.iter().any(|bound| bound == component)
    };
    connected.into_iter().filter(is_meant).map(|record| record.without(component, at)).collect()
}

/// Why there is nobody to sign in for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoSignIn {
    Nothing,
    /// What is there waits for a key the user has to enter.
    KeysFirst,
}

/// Which of the `connectors` of a package the user signs in to: the first that waits for a sign-in, or else the first
/// whose service refused what is held or asks for one nobody announced (`is_asked`). What each still waits for is in
/// `unmet` ([`outstanding`]). One that `is_anew` takes the place of what they are signed in with, which nobody has to ask
/// for.
pub fn next_sign_in<'a>(
    connectors: &'a [ConnectorDefinition],
    unmet: &[(ConnectorDefinition, ConnectorNeeds)],
    is_asked: impl Fn(&ConnectorDefinition) -> bool,
    is_anew: bool,
) -> Result<&'a ConnectorDefinition, NoSignIn> {
    let waits_for = |one: &ConnectorDefinition| unmet.iter().find(|(own, _)| own == one).map(|(_, needs)| needs);
    let announced = connectors.iter().find(|one| waits_for(one).is_some_and(|needs| needs.login.is_some()));
    let asked = || connectors.iter().find(|one| (is_anew || is_asked(one)) && sign_in_of(one).is_some());
    let is_waiting = || connectors.iter().any(|one| waits_for(one).is_some_and(|needs| !needs.is_empty()));
    let nobody = || if is_waiting() { NoSignIn::KeysFirst } else { NoSignIn::Nothing };
    announced.or_else(asked).ok_or_else(nobody)
}

/// What a connector still has to be given: the needs of its definition no authorization covers.
/// `secrets` are the ids of the secrets the ledger holds a credential reference for, which is where
/// the engine reads them from.
pub fn outstanding<'a>(
    component: &str,
    needs: &ConnectorNeeds,
    secrets: impl IntoIterator<Item = &'a String> + Clone,
    connections: &[ConnectionRecordV1],
    now: UtcTimestamp,
) -> ConnectorNeeds {
    let held = |id: &String| secrets.clone().into_iter().any(|held| held == id);
    let signed_in = |login: &LoginNeed| connections.iter().any(|record| record.authorizes(component, login, now));
    ConnectorNeeds {
        secrets: needs.secrets.iter().filter(|id| !held(id)).cloned().collect(),
        login: needs.login.clone().filter(|login| !signed_in(login)),
    }
}

/// The keys the connectors in `unmet` wait for, each with what is [`outstanding`], or only those of the connector `part`:
/// by the id of each, what the `secrets` of the definition call it.
pub fn missing_keys(
    unmet: &[(ConnectorDefinition, ConnectorNeeds)],
    part: Option<&str>,
    secrets: &[Value],
) -> BTreeMap<String, String> {
    let waiting = unmet.iter().filter(|(connector, _)| part.is_none_or(|part| part == connector.entry_id));
    let ids = waiting.flat_map(|(_, needs)| &needs.secrets);
    ids.map(|id| (id.clone(), name_of(secrets, id).to_owned())).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::ProjectId;
    use serde_json::json;

    use super::*;
    use crate::standing::ConnectorWait;

    const NOON: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_798_718_400_000);
    const LATER: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_798_722_000_000);

    fn account() -> AuthorizedAccount {
        AuthorizedAccount {
            handler_id: String::from("mcp-oauth"),
            service_id: String::from("notes"),
            account_label: String::from("ada@example.test"),
            reuse_key: String::from("notes:ada"),
            expires_at: None,
        }
    }

    fn package(id: &str) -> PackageId {
        PackageId::new(id).unwrap()
    }

    fn made(
        account: AuthorizedAccount,
        component: &str,
        at: UtcTimestamp,
    ) -> Result<ConnectionRecordV1, ConnectionRefusal> {
        ConnectionRecordV1::ready(account, (&package("acme:notes"), &InstallScope::Global), component, at)
    }

    fn login(service: &str) -> LoginNeed {
        LoginNeed { service_id: service.to_owned(), server_url: String::from("https://notes.example.test/mcp") }
    }

    /// A record in the shape `package-codepuppy-connection.ts` writes.
    fn stored() -> Value {
        json!({
            "schema": "codepuppy.connection-record.v1",
            "connectionId": "c-0123456789abcdef0123456789abcdef",
            "handlerId": "mcp-oauth",
            "serviceId": "notes",
            "accountLabel": "ada@example.test",
            "reuseKey": "notes:ada",
            "state": "ready",
            "packageBindings": ["mcp:notes"],
            "createdAt": "2026-12-31T12:00:00.000Z",
            "updatedAt": "2026-12-31T12:00:00.000Z"
        })
    }

    #[test]
    fn a_record_round_trips_in_the_published_shape() {
        let record = ConnectionRecordV1::read(&stored().to_string()).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&record.to_json()).unwrap(), stored());

        let made = made(account(), "mcp:notes", NOON).unwrap();
        assert_eq!(ConnectionRecordV1::read(&made.to_json()).unwrap(), made);
    }

    #[test]
    fn a_field_the_shape_does_not_have_such_as_a_credential_is_refused() {
        for (field, value) in [
            ("accessToken", json!("secret")),
            ("schema", json!("codepuppy.connection-record.v2")),
            ("connectionId", json!("c-0123")),
            ("connectionId", json!("c-0123456789ABCDEF0123456789abcdef")),
            ("handlerId", json!("MCP")),
            ("serviceId", json!("")),
            ("accountLabel", json!("  ")),
            ("accountLabel", json!("a".repeat(121))),
            ("reuseKey", json!("-notes")),
            ("state", json!("expired")),
            ("packageBindings", json!(["b", "a"])),
            ("packageBindings", json!(["a", "a"])),
            ("createdAt", json!("yesterday")),
            ("expiresAt", json!(5)),
        ] {
            let mut record = stored();
            record[field] = value.clone();
            assert!(ConnectionRecordV1::read(&record.to_string()).is_err(), "{field}: {value}");
        }
    }

    #[test]
    fn signing_in_again_renews_the_one_record_and_keeps_what_else_uses_it() {
        let first = made(account(), "mcp:notes", NOON).unwrap();
        let again = made(account(), "mcp:board", LATER).unwrap().renewing(&first);
        assert_eq!(again.id(), first.id());
        assert_eq!((again.created_at, again.updated_at), (NOON, LATER));
        assert_eq!(again.components, ["mcp:board", "mcp:notes"]);

        let other = AuthorizedAccount { reuse_key: String::from("notes:grace"), ..account() };
        let other = made(other, "mcp:notes", LATER).unwrap();
        assert_ne!(other.id(), first.id());
        assert_eq!(other.clone().renewing(&first), other, "another account is another connection");
    }

    #[test]
    fn who_signs_out_of_one_connector_stays_signed_in_with_the_others_and_asks_again_there() {
        let notes = remote("mcp:notes", "https://notes.example/mcp", Some("notes"));
        let board = remote("mcp:board", "https://notes.example/mcp", Some("notes"));
        let first = made(account(), "mcp:notes", NOON).unwrap();
        let both = made(account(), "mcp:board", NOON).unwrap().renewing(&first);
        let of = |service: &str| AuthorizedAccount {
            service_id: service.to_owned(),
            reuse_key: service.to_owned(),
            ..account()
        };
        // Another account there, from before, and another service.
        let earlier =
            made(AuthorizedAccount { reuse_key: String::from("notes:grace"), ..account() }, "mcp:notes", NOON);
        let connected = vec![both.clone(), earlier.unwrap(), made(of("docs"), "mcp:notes", NOON).unwrap()];
        assert!(is_signed_in(&notes, &connected, LATER) && is_signed_in(&board, &connected, LATER));

        let [login_of_notes, login_of_board] = [&notes, &board].map(|connector| sign_in_of(connector).unwrap());
        let changed = signed_out(connected, "mcp:notes", &login_of_notes, LATER);
        let ids: Vec<_> = changed.iter().map(ConnectionRecordV1::id).collect();
        assert_eq!((ids.len(), ids[0]), (2, both.id()), "that of the other service stays as it is");
        assert!(!is_signed_in(&notes, &changed, LATER) && is_signed_in(&board, &changed, LATER));
        assert_eq!(
            changed.iter().map(ConnectionRecordV1::state).collect::<Vec<_>>(),
            [ConnectionState::Ready, ConnectionState::Disconnected]
        );
        // It is read as it was written, and nobody is signed in again by it.
        let kept = ConnectionRecordV1::read(&changed[1].to_json()).unwrap();
        assert_eq!((&kept, kept.updated_at), (&changed[1], LATER));

        let changed = signed_out(changed, "mcp:board", &login_of_board, LATER);
        assert_eq!(changed.iter().map(ConnectionRecordV1::state).collect::<Vec<_>>(), [ConnectionState::Disconnected]);
        // Signing in again does not bring the other connector back.
        let again = made(account(), "mcp:notes", LATER).unwrap().renewing(&changed[0]);
        assert_eq!(
            (again.components.as_slice(), again.state),
            (&[String::from("mcp:notes")][..], ConnectionState::Ready)
        );
    }

    #[test]
    fn another_package_or_scope_never_inherits_the_connection() {
        let record = made(account(), "mcp:notes", NOON).unwrap();
        let project =
            InstallScope::Project { project_id: codepuppy_contracts::entities::ProjectId::new("p1").unwrap() };
        assert!(record.was_made_for(&package("acme:notes"), &InstallScope::Global));
        assert!(!record.was_made_for(&package("evil:notes"), &InstallScope::Global));
        assert!(!record.was_made_for(&package("acme:notes"), &project));

        let elsewhere =
            ConnectionRecordV1::ready(account(), (&package("evil:notes"), &InstallScope::Global), "mcp:notes", LATER);
        assert_ne!(elsewhere.unwrap().id(), record.id(), "it is another row, so neither takes the other's");
    }

    /// The ledger keeps what was connected when its package is removed, and names no package there any more.
    #[test]
    fn a_package_that_comes_back_has_what_was_connected_for_it_and_none_has_what_another_was() {
        let key = |id: &str, scope: InstallScope| PackageKey { id: package(id), scope };
        let (notes, docs) = (key("acme:notes", InstallScope::Global), key("acme:docs", InstallScope::Global));
        let project = InstallScope::Project { project_id: ProjectId::new("prj_1").unwrap() };
        let made_for_notes = made(account(), "mcp:notes", NOON).unwrap();
        let row = made_for_notes.to_json();
        let of = |connections: &Connections, key: &PackageKey| connections.of(key).len();

        let removed = Connections::read([(None, row.clone()), (None, String::from("{}"))]);
        assert_eq!(removed.of(&notes), [made_for_notes]);
        assert_eq!((of(&removed, &docs), of(&removed, &key("acme:notes", project))), (0, 0));
        let named = Connections::read([(Some(docs.clone()), row)]);
        assert_eq!((of(&named, &notes), of(&named, &docs)), (0, 1), "the ledger says whose it is");

        let again = named.renewed(made(account(), "mcp:extra", LATER).unwrap());
        assert!(again.authorizes("mcp:notes", &login("notes"), LATER), "what else uses it goes on");
    }

    #[test]
    fn only_a_ready_unexpired_record_of_the_same_service_and_component_authorizes() {
        let ready = made(account(), "mcp:notes", NOON).unwrap();
        assert!(ready.authorizes("mcp:notes", &login("notes"), LATER));
        assert!(!ready.authorizes("mcp:board", &login("notes"), LATER));
        assert!(!ready.authorizes("mcp:notes", &login("board"), LATER));

        let expiring = AuthorizedAccount { expires_at: Some(LATER), ..account() };
        let expiring = made(expiring, "mcp:notes", NOON).unwrap();
        assert!(expiring.authorizes("mcp:notes", &login("notes"), NOON));
        assert!(!expiring.authorizes("mcp:notes", &login("notes"), LATER));

        let mut gone = stored();
        gone["state"] = json!("disconnected");
        let gone = ConnectionRecordV1::read(&gone.to_string()).unwrap();
        assert!(!gone.authorizes("mcp:notes", &login("notes"), NOON));
    }

    #[test]
    fn a_secret_is_covered_by_its_credential_reference_and_a_sign_in_by_its_record() {
        let needs = ConnectorNeeds { secrets: vec![String::from("API_KEY")], login: Some(login("notes")) };
        let record = made(account(), "mcp:notes", NOON).unwrap();
        let held = [String::from("API_KEY")];

        assert_eq!(outstanding("mcp:notes", &needs, [], &[], NOON), needs);
        let signed_in = outstanding("mcp:notes", &needs, [], std::slice::from_ref(&record), NOON);
        assert_eq!((signed_in.secrets.as_slice(), signed_in.login), (&held[..], None), "the key is still missing");
        assert!(outstanding("mcp:notes", &needs, &held, &[record], NOON).is_empty());
    }

    #[test]
    fn a_key_that_is_being_read_is_none_the_user_is_asked_for() {
        let left = |keys: &[&str], login: Option<LoginNeed>| {
            let secrets = keys.iter().map(|key| (*key).to_owned()).collect();
            ConnectorNeeds { secrets, login }.of_the_user(|id| id == "TOKEN")
        };
        assert!(left(&["TOKEN"], None).is_empty());
        let (another, sign_in) =
            (left(&["TOKEN", "SPACE"], Some(login("notes"))), left(&["TOKEN"], Some(login("notes"))));
        assert_eq!(another.secrets, ["SPACE"], "that one is missing for all the first may say");
        assert_eq!([&another, &sign_in].map(ConnectorWait::from), [ConnectorWait::Key, ConnectorWait::SignIn]);
    }

    /// A remote connector at `url`, whose definition names `service` when it announces a sign-in.
    fn remote(entry: &str, url: &str, service: Option<&str>) -> ConnectorDefinition {
        let login = service.map(|service| LoginNeed { service_id: service.to_owned(), server_url: url.to_owned() });
        ConnectorDefinition {
            entry_id: entry.to_owned(),
            name: entry.to_owned(),
            endpoint: ConnectorEndpoint::Http { url: Some(url.to_owned()), event_stream: false },
            needs: ConnectorNeeds { secrets: Vec::new(), login },
        }
    }

    #[test]
    fn the_keys_that_are_missing_are_told_by_what_their_package_calls_them_for_all_of_it_or_for_one_part() {
        let waits = |part: &str, keys: &[&str]| {
            let secrets = keys.iter().map(|key| (*key).to_owned()).collect();
            (remote(part, "https://notes.example/mcp", None), ConnectorNeeds { secrets, login: None })
        };
        let unmet = [waits("mcp:notes", &["SPACE", "TOKEN"]), waits("mcp:board", &["TOKEN", "BOARD"])];
        let secrets = [json!({ "id": "TOKEN", "label": "Your token" }), json!({ "id": "BOARD", "label": "" })];
        let told = |part| missing_keys(&unmet, part, &secrets).into_iter().collect::<Vec<_>>();
        let is = |keys: &[(&str, &str)]| {
            keys.iter().map(|(id, name)| ((*id).to_owned(), (*name).to_owned())).collect::<Vec<_>>()
        };
        let (token, board, space) = (("TOKEN", "Your token"), ("BOARD", "BOARD"), ("SPACE", "SPACE"));
        assert_eq!(told(None), is(&[board, space, token]), "each once");
        assert_eq!(told(Some("mcp:notes")), is(&[space, token]));
        assert_eq!(told(Some("mcp:clock")), is(&[]));
    }

    #[test]
    fn a_connector_signs_in_with_the_service_it_names_or_else_with_the_one_at_its_address() {
        let announced = remote("mcp:notes", "https://notes.example/mcp", Some("notes"));
        let silent = remote("mcp:docs", "https://docs.example/mcp", None);
        let [asked, asked_silent] = [&announced, &silent].map(|connector| sign_in_of(connector).unwrap());
        assert_eq!(asked, announced.needs.login.clone().unwrap());
        assert!(
            asked_silent.service_id.starts_with("server-") && asked_silent.server_url == "https://docs.example/mcp"
        );
        for moved in [
            remote("mcp:notes", "https://notes.example/mcp", Some("others")),
            remote("mcp:notes", "https://elsewhere.example/mcp", Some("notes")),
            remote("mcp:notes", "https://notes.example/mcp", None),
        ] {
            assert_ne!(sign_in_of(&moved), Some(asked.clone()), "it is at another service");
        }
        let process = ConnectorEndpoint::Stdio { command: vec![Some(String::from("notes"))] };
        assert_eq!(
            sign_in_of(&ConnectorDefinition { endpoint: process, needs: ConnectorNeeds::default(), ..announced }),
            None
        );
    }

    #[test]
    fn the_user_signs_in_for_what_waits_for_it_before_what_was_refused_and_after_its_keys() {
        let candidate = |connector: ConnectorDefinition, waits_for: ConnectorNeeds, is_asked: bool| {
            (connector, waits_for, is_asked)
        };
        let none = ConnectorNeeds::default;
        let docs = remote("mcp:docs", "https://docs.example/mcp", None);
        let notes = remote("mcp:notes", "https://notes.example/mcp", Some("notes"));
        let next = |candidates: Vec<(ConnectorDefinition, ConnectorNeeds, bool)>, is_anew| {
            let connectors: Vec<_> = candidates.iter().map(|(connector, ..)| connector.clone()).collect();
            let waits = candidates.iter().filter(|(_, needs, _)| !needs.is_empty());
            let unmet: Vec<_> = waits.map(|(connector, needs, _)| (connector.clone(), needs.clone())).collect();
            let is_asked =
                |of: &ConnectorDefinition| candidates.iter().any(|(one, _, is_asked)| one == of && *is_asked);
            let next = next_sign_in(&connectors, &unmet, is_asked, is_anew)?;
            Ok((next.entry_id.clone(), sign_in_of(next).unwrap().service_id))
        };
        let found = |candidates| next(candidates, false);
        let silent = candidate(docs.clone(), none(), false);
        assert_eq!(found(vec![silent.clone()]), Err(NoSignIn::Nothing));
        assert!(next(vec![silent], true).unwrap().1.starts_with("server-"), "they want another account there");
        let refused = candidate(docs.clone(), none(), true);
        let waits = candidate(notes.clone(), notes.needs.clone(), false);
        assert_eq!(found(vec![refused.clone(), waits]).unwrap(), (String::from("mcp:notes"), String::from("notes")));
        let (first, service) = found(vec![candidate(notes.clone(), none(), false), refused]).unwrap();
        assert!(first == "mcp:docs" && service.starts_with("server-"), "{first} {service}");
        let key = ConnectorNeeds { secrets: vec![String::from("TOKEN")], login: None };
        assert_eq!(found(vec![candidate(docs, key, false)]), Err(NoSignIn::KeysFirst));
        // One whose sign-in is recorded already is signed in to again once its service says so.
        assert_eq!(found(vec![candidate(notes, none(), true)]).unwrap().1, "notes");
    }
}
