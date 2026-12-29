//! What the user asks of their accounts with the services of connectors, from the press to what the ledger has to know of
//! it (writer `mcp-governance`): to sign in, to take another account and to sign out.
//!
//! Each of that takes its time, and meanwhile another window asks something of the same connector, its package goes, or
//! the user takes everything back. So what was carried out does not count by itself: [`ConnectorAccounts::book`] says
//! what of it goes into the ledger. The account the user has stays until the sign-in to another one is complete.

use std::collections::HashMap;
use std::sync::Arc;

use codepuppy_contracts::primitives::UtcTimestamp;

use self::line::{CarriedOut, Place, SignInLine};
use crate::connection::{
    AuthorizationFailure, AuthorizationRequest, AuthorizedAccount, ConnectionRecordV1, ConnectionRefusal, Connections,
    ConnectorAuthorizerPort, sign_in_of, signed_out,
};
use crate::definition::{ConnectorDefinition, LoginNeed};
use crate::in_use::{Begun, BegunStep, InUse, SignIns};
use crate::key::PackageKey;
use crate::sign_in::{SignInCourse, SignInFailure, SignInFault};

mod line;

/// Who carries out what is asked.
pub type Authorizer = Arc<dyn ConnectorAuthorizerPort>;

/// What was asked and is not over yet.
#[derive(Debug, Default)]
pub struct ConnectorAccounts {
    sign_ins: SignIns,
    line: SignInLine,
    /// The service each connector was signed out of last that did not confirm that it took back what it gave, by the
    /// package and the entry there.
    unconfirmed: HashMap<(PackageKey, String), LoginNeed>,
}

/// A sign-in, ready to be asked of the user.
pub struct PendingSignIn {
    by: Authorizer,
    place: Place,
    turn: u64,
    begun: Begun,
    request: AuthorizationRequest,
}

/// The way out of a connector the user is signed in to, ready to be taken.
pub struct PendingSignOut {
    by: Authorizer,
    place: Place,
    package: PackageKey,
    request: AuthorizationRequest,
}

/// What was carried out, on its way to the ledger.
pub struct AccountDone {
    carried_out: CarriedOut,
    package: PackageKey,
    request: AuthorizationRequest,
    /// The sign-in, and the account it came to. `None` once nobody is signed in any more.
    signed_in: Option<(Begun, AuthorizedAccount)>,
    /// The service is done with it as well. One may have to hear of a sign-out yet.
    is_confirmed: bool,
}

/// What the ledger has to know of the account with one connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountChange {
    pub package: PackageKey,
    /// The id of the connector in the definition of the package.
    pub entry: String,
    pub records: Vec<ConnectionRecordV1>,
    /// The service the user signed out of.
    left: Option<LoginNeed>,
}

/// Why a sign-in that the user finished connects nothing.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotBooked {
    #[error(transparent)]
    Authorization(#[from] AuthorizationFailure),
    #[error(transparent)]
    Record(#[from] ConnectionRefusal),
}

impl ConnectorAccounts {
    /// The user wants to sign in as `request` says to a connector of `package`, which `is_allowed` to run or not. The
    /// one that waits for them ends as cancelled.
    pub fn sign_in(
        &mut self,
        by: Authorizer,
        package: &PackageKey,
        request: AuthorizationRequest,
        is_allowed: bool,
    ) -> PendingSignIn {
        let turn = by.take_turn();
        let step = BegunStep::SignIn { login: request.login.clone(), turn, was_allowed: is_allowed };
        let begun = Begun { package: package.clone(), entry: request.entry_id.clone(), step };
        self.sign_ins.asked(begun.clone());
        let place = self.line.stand(package, &request.entry_id);
        PendingSignIn { by, place, turn, begun, request }
    }

    /// The user wants out of the connector of `package` that `request` is about. A sign-in with it that goes on ends as
    /// cancelled.
    pub fn sign_out(&mut self, by: Authorizer, package: &PackageKey, request: AuthorizationRequest) -> PendingSignOut {
        if self.sign_ins.end_those_of(package, &request.entry_id) {
            by.take_turn();
        }
        let place = self.line.stand(package, &request.entry_id);
        PendingSignOut { by, place, package: package.clone(), request }
    }

    /// Ends the sign-in that waits for the user as cancelled, and with it any that they finished and nobody booked yet.
    /// Returns the number of this turn, each one more than the one before; a sign-in the user asks for takes one as
    /// well.
    pub fn end_all(&mut self, by: Option<&Authorizer>) -> u64 {
        self.sign_ins = SignIns::default();
        by.map_or(0, |by| by.take_turn())
    }

    /// Ends the sign-ins that nothing can come of as things are `now`.
    pub fn end_what_is_over(&mut self, by: Option<&Authorizer>, now: &InUse) {
        if self.sign_ins.end_what_is_over(now)
            && let Some(by) = by
        {
            by.take_turn();
        }
    }

    /// Whether the user signed out of `connector` of `package` last without a word of its service that it took back what
    /// it gave: they may still end the access in their account there.
    pub fn is_unconfirmed(&self, package: &PackageKey, connector: &ConnectorDefinition) -> bool {
        let left = self.unconfirmed.get(&(package.clone(), connector.entry_id.clone()));
        left.is_some_and(|left| sign_in_of(connector).as_ref() == Some(left))
    }

    /// What the ledger has to know of what is `done` as things are `now`, where it has `connected`. Nothing of a sign-out
    /// after which the user signed in again already.
    pub fn book(
        &mut self,
        done: AccountDone,
        now: &InUse,
        connected: &Connections,
        at: UtcTimestamp,
    ) -> Result<Option<AccountChange>, NotBooked> {
        let AccountDone { carried_out, package, request, signed_in, is_confirmed } = done;
        let AuthorizationRequest { entry_id: entry, login, .. } = request;
        let of = (package.clone(), entry.clone());
        let Some((begun, account)) = signed_in else {
            return Ok(carried_out.counts().then(|| {
                if is_confirmed {
                    self.unconfirmed.remove(&of)
                } else {
                    self.unconfirmed.insert(of, login.clone())
                };
                let records = signed_out(connected.of(&package), &entry, &login, at);
                AccountChange { package, entry, records, left: Some(login) }
            }));
        };
        // The package may have gone while the user was signing in, or be at another service by now.
        if !self.sign_ins.book(&begun, now) {
            return Err(AuthorizationFailure::Cancelled.into());
        }
        let record = ConnectionRecordV1::ready(account, (&package.id, &package.scope), &entry, at)?;
        if !record.authorizes(&entry, &login, at) {
            // An account of another service, or one that is over already, connects nothing.
            return Err(AuthorizationFailure::from(SignInFault::StillWanted).into());
        }
        if !carried_out.counts() {
            return Err(AuthorizationFailure::Cancelled.into());
        }
        self.unconfirmed.remove(&of);
        Ok(Some(AccountChange { package, entry, records: vec![connected.renewed(record)], left: None }))
    }
}

impl PendingSignIn {
    /// The id of the connector it is with in the definition of the package.
    pub fn entry(&self) -> &str {
        &self.request.entry_id
    }

    /// Waits until whatever was asked of the connector before is over and then for the user, who hears in `course` how
    /// it goes.
    pub fn run(self, course: &SignInCourse) -> Result<AccountDone, AuthorizationFailure> {
        let Self { by, place, turn, begun, request } = self;
        place.wait();
        let account = by.authorize_in_turn(turn, &request, course)?;
        let (package, signed_in) = (begun.package.clone(), Some((begun, account)));
        Ok(AccountDone { carried_out: place.carried_out(), package, request, signed_in, is_confirmed: true })
    }
}

impl PendingSignOut {
    /// Signs out once whatever was asked of the connector before is over.
    pub fn run(self) -> Result<AccountDone, SignInFailure> {
        let Self { by, place, package, request } = self;
        place.wait();
        let is_confirmed = by.sign_out(&request)?;
        Ok(AccountDone { carried_out: place.carried_out(), package, request, signed_in: None, is_confirmed })
    }
}

impl AccountChange {
    /// Whether `connector`, as it is set up now, asks for a sign-in because the user signed out of it.
    pub fn leaves(&self, connector: &ConnectorDefinition) -> bool {
        self.left.is_some() && connector.entry_id == self.entry && sign_in_of(connector) == self.left
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use codepuppy_contracts::entities::{InstallScope, PackageId};
    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;
    use crate::connection::{ConnectionState, is_signed_in};
    use crate::definition::{ConnectorEndpoint, ConnectorNeeds};
    use crate::in_use::ConnectorInUse;

    const NOON: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_798_718_400_000);

    /// A user who signs in with every service that asks, for as long as it is their turn.
    #[derive(Default)]
    struct User {
        turn: AtomicU64,
        /// What becomes of the next ways out instead of a confirmed one, the last one first.
        outs: Mutex<Vec<Result<bool, SignInFailure>>>,
    }

    impl ConnectorAuthorizerPort for User {
        fn take_turn(&self) -> u64 {
            self.turn.fetch_add(1, Ordering::SeqCst) + 1
        }

        fn authorize_in_turn(
            &self,
            turn: u64,
            request: &AuthorizationRequest,
            _: &SignInCourse,
        ) -> Result<AuthorizedAccount, AuthorizationFailure> {
            if self.turn.load(Ordering::SeqCst) != turn {
                return Err(AuthorizationFailure::Cancelled);
            }
            let service = request.login.service_id.clone();
            Ok(AuthorizedAccount {
                handler_id: String::from("mcp-oauth"),
                service_id: service.clone(),
                account_label: request.connector.clone(),
                reuse_key: service,
                expires_at: None,
            })
        }

        fn sign_out(&self, _: &AuthorizationRequest) -> Result<bool, SignInFailure> {
            self.outs.lock().unwrap().pop().unwrap_or(Ok(true))
        }
    }

    fn package() -> PackageKey {
        PackageKey { id: PackageId::new("acme:notes").unwrap(), scope: InstallScope::Global }
    }

    /// The connector `entry` at the address of `service`.
    fn connector(entry: &str, service: &str) -> ConnectorDefinition {
        let url = format!("https://{service}.example/mcp");
        let login = LoginNeed { service_id: service.to_owned(), server_url: url.clone() };
        ConnectorDefinition {
            entry_id: entry.to_owned(),
            name: entry.to_owned(),
            endpoint: ConnectorEndpoint::Http { url: Some(url), event_stream: false },
            needs: ConnectorNeeds { secrets: Vec::new(), login: Some(login) },
        }
    }

    fn request(of: &ConnectorDefinition) -> AuthorizationRequest {
        AuthorizationRequest {
            package: package().id,
            entry_id: of.entry_id.clone(),
            name: of.name.clone(),
            project: None,
            connector: of.name.clone(),
            login: sign_in_of(of).unwrap(),
        }
    }

    fn on(connectors: &[&ConnectorDefinition]) -> InUse {
        let on = |of: &&ConnectorDefinition| ConnectorInUse {
            package: package(),
            entry: of.entry_id.clone(),
            setup: Sha256Digest::hash_bytes(b"1"),
            login: sign_in_of(of),
            is_allowed: true,
            waits: false,
        };
        InUse { connectors: connectors.iter().map(on).collect(), engine: None }
    }

    /// Two windows of one user, and the ledger.
    struct Desk {
        accounts: ConnectorAccounts,
        user: Arc<User>,
        ledger: Vec<(Option<PackageKey>, String)>,
    }

    impl Desk {
        fn new() -> Self {
            Self { accounts: ConnectorAccounts::default(), user: Arc::default(), ledger: Vec::new() }
        }

        fn signs_in(&mut self, to: &ConnectorDefinition) -> PendingSignIn {
            let by = Arc::<User>::clone(&self.user);
            self.accounts.sign_in(by, &package(), request(to), true)
        }

        fn signs_out(&mut self, of: &ConnectorDefinition) -> PendingSignOut {
            let by = Arc::<User>::clone(&self.user);
            self.accounts.sign_out(by, &package(), request(of))
        }

        fn connected(&self) -> Connections {
            Connections::read(self.ledger.clone())
        }

        /// The ledger takes what is `done`. Whether anything of it counts.
        fn books(&mut self, done: AccountDone, now: &InUse) -> Result<bool, NotBooked> {
            let connected = self.connected();
            let Some(change) = self.accounts.book(done, now, &connected, NOON)? else { return Ok(false) };
            for record in change.records {
                self.ledger.retain(|(_, row)| ConnectionRecordV1::read(row).unwrap().id() != record.id());
                self.ledger.push((Some(change.package.clone()), record.to_json()));
            }
            Ok(true)
        }

        fn is_in(&self, connector: &ConnectorDefinition) -> bool {
            is_signed_in(connector, &self.connected().of(&package()), NOON)
        }
    }

    fn done(pending: PendingSignIn) -> Result<AccountDone, AuthorizationFailure> {
        pending.run(&SignInCourse::default())
    }

    const CANCELLED: NotBooked = NotBooked::Authorization(AuthorizationFailure::Cancelled);

    #[test]
    fn a_finished_sign_in_counts_once_and_only_while_its_connector_is_at_that_service() {
        let (notes, moved) = (connector("mcp:notes", "notes"), connector("mcp:notes", "elsewhere"));
        for (what, now, counts) in [
            ("it is as it was", on(&[&notes]), Ok(true)),
            ("it is at another service", on(&[&moved]), Err(CANCELLED)),
            ("its package is gone", on(&[]), Err(CANCELLED)),
        ] {
            let mut desk = Desk::new();
            let finished = done(desk.signs_in(&notes)).unwrap();
            assert!(!desk.is_in(&notes), "nobody has recorded it yet");
            assert_eq!(desk.books(finished, &now), counts, "{what}");
            assert_eq!(desk.is_in(&notes), counts == Ok(true), "{what}");
        }

        // Everything is taken back while the user is done and nobody has recorded it.
        let mut desk = Desk::new();
        let finished = done(desk.signs_in(&notes)).unwrap();
        let waits = desk.signs_in(&notes);
        let by: Authorizer = Arc::<User>::clone(&desk.user);
        assert_eq!((desk.accounts.end_all(Some(&by)), desk.accounts.end_all(None)), (3, 0));
        assert_eq!(done(waits).err(), Some(AuthorizationFailure::Cancelled));
        assert_eq!(desk.books(finished, &on(&[&notes])), Err(CANCELLED));
        assert!(!desk.is_in(&notes));
    }

    #[test]
    fn a_change_ends_the_sign_in_that_waits_only_where_nothing_can_come_of_it() {
        let [notes, docs] = [connector("mcp:notes", "notes"), connector("mcp:docs", "docs")];
        let mut desk = Desk::new();
        let by: Authorizer = Arc::<User>::clone(&desk.user);
        let waits = desk.signs_in(&notes);
        desk.accounts.end_what_is_over(Some(&by), &on(&[&notes]));
        let finished = done(waits).expect("another package changed");
        let waits = desk.signs_in(&docs);
        desk.accounts.end_what_is_over(Some(&by), &on(&[&notes]));
        assert_eq!(done(waits).err(), Some(AuthorizationFailure::Cancelled), "it was switched off");
        assert_eq!(desk.books(finished, &on(&[&notes])), Ok(true), "that is another connector");
    }

    /// The account the user has is theirs until they have the next one or left it.
    #[test]
    fn who_signs_out_ends_the_sign_in_that_goes_on_there_and_no_other() {
        let [notes, docs] = [connector("mcp:notes", "notes"), connector("mcp:docs", "docs")];
        let now = on(&[&notes, &docs]);
        let mut desk = Desk::new();
        for to in [&notes, &docs] {
            let finished = done(desk.signs_in(to)).unwrap();
            assert_eq!(desk.books(finished, &now), Ok(true));
        }

        let another = desk.signs_in(&docs);
        let out = desk.signs_out(&notes);
        let change = {
            let connected = desk.connected();
            desk.accounts.book(out.run().unwrap(), &now, &connected, NOON).unwrap().unwrap()
        };
        assert_eq!(
            change.records.iter().map(ConnectionRecordV1::state).collect::<Vec<_>>(),
            [ConnectionState::Disconnected]
        );
        assert!(change.leaves(&notes) && !change.leaves(&docs));
        assert!(!change.leaves(&connector("mcp:notes", "elsewhere")), "nobody signed out there");
        assert!(done(another).is_ok(), "that is with another connector");

        // The next account waits for the user in one window, and they leave in the other.
        let another = desk.signs_in(&notes);
        let out = desk.signs_out(&notes);
        assert_eq!(done(another).err(), Some(AuthorizationFailure::Cancelled));
        assert!(desk.is_in(&notes), "until they are out");
        assert_eq!(desk.books(out.run().unwrap(), &now), Ok(true));
        assert_eq!((desk.is_in(&notes), desk.is_in(&docs)), (false, true));
    }

    #[test]
    fn of_what_is_asked_of_one_connector_the_last_counts_whatever_the_ledger_hears_of_first() {
        let notes = connector("mcp:notes", "notes");
        let now = on(&[&notes]);
        let mut desk = Desk::new();
        // They leave, and are signed in again before the ledger heard of that.
        let out = desk.signs_out(&notes).run().unwrap();
        let again = done(desk.signs_in(&notes)).unwrap();
        assert_eq!(desk.books(again, &now), Ok(true));
        assert_eq!((desk.books(out, &now), desk.is_in(&notes)), (Ok(false), true));
        let [first, last] = [(); 2].map(|()| done(desk.signs_in(&notes)).unwrap());
        assert_eq!((desk.books(last, &now), desk.books(first, &now)), (Ok(true), Err(CANCELLED)));

        // What could not be left stays.
        desk.user.outs.lock().unwrap().push(Err(SignInFailure::new(SignInFault::OutOfReach)));
        let kept = desk.signs_out(&notes).run().err();
        assert_eq!((kept, desk.is_in(&notes)), (Some(SignInFailure::new(SignInFault::OutOfReach)), true));
        let out = desk.signs_out(&notes).run().unwrap();
        assert_eq!((desk.books(out, &now), desk.is_in(&notes)), (Ok(true), false));
    }

    /// They are out here whatever the service says. What it did not confirm is known until they sign in again or sign out
    /// with its word, and is nothing against another service the connector is at by then.
    #[test]
    fn a_sign_out_the_service_did_not_confirm_is_known_until_that_is_over() {
        let [notes, docs] = [connector("mcp:notes", "notes"), connector("mcp:docs", "docs")];
        let now = on(&[&notes, &docs]);
        let mut desk = Desk::new();
        let is_said = |desk: &Desk, of: &ConnectorDefinition| desk.accounts.is_unconfirmed(&package(), of);
        let leaves = |desk: &mut Desk, says: Result<bool, SignInFailure>| {
            desk.user.outs.lock().unwrap().push(says);
            let out = desk.signs_out(&notes).run().map(|out| desk.books(out, &now).unwrap());
            (out.is_ok(), [&notes, &docs].map(|of| is_said(desk, of)))
        };
        assert_eq!(leaves(&mut desk, Ok(false)), (true, [true, false]));
        assert_eq!(leaves(&mut desk, Err(SignInFailure::new(SignInFault::OutOfReach))), (false, [true, false]));
        assert!(!is_said(&desk, &connector("mcp:notes", "elsewhere")), "nobody signed out there");
        assert_eq!(leaves(&mut desk, Ok(true)), (true, [false; 2]));

        assert_eq!(leaves(&mut desk, Ok(false)), (true, [true, false]));
        let again = done(desk.signs_in(&notes)).unwrap();
        assert!(is_said(&desk, &notes), "nobody has recorded it yet");
        assert_eq!((desk.books(again, &now), is_said(&desk, &notes)), (Ok(true), false));
    }

    #[test]
    fn an_account_that_does_not_authorize_the_connector_is_not_recorded() {
        let notes = connector("mcp:notes", "notes");
        let mut desk = Desk::new();
        for (change, why) in [
            (
                (|account: &mut AuthorizedAccount| account.service_id = String::from("docs"))
                    as fn(&mut AuthorizedAccount),
                NotBooked::Authorization(SignInFault::StillWanted.into()),
            ),
            (|account| account.expires_at = Some(NOON), NotBooked::Authorization(SignInFault::StillWanted.into())),
            (|account| account.account_label = String::new(), NotBooked::Record(ConnectionRefusal("accountLabel"))),
        ] {
            let mut finished = done(desk.signs_in(&notes)).unwrap();
            change(&mut finished.signed_in.as_mut().unwrap().1);
            assert_eq!(desk.books(finished, &on(&[&notes])), Err(why));
            assert!(desk.ledger.is_empty());
        }
    }
}
