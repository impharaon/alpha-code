//! What the user asks of their accounts with the services of connectors, from the press to what the ledger has to know of
//! it (writer `mcp-governance`): to sign in, to take another account and to sign out.
//!
//! Each of that takes its time, and meanwhile another window asks something of the same connector, its package goes, or
//! the user takes everything back. So what was carried out does not count by itself: [`ConnectorAccounts::book`] says
//! what of it goes into the ledger. The account the user has stays until the sign-in to another one is complete.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::UtcTimestamp;

use self::line::{Asked, CarriedOut, Place, SignInLine};
use crate::connection::{
    AuthorizationFailure, AuthorizationRequest, AuthorizedAccount, ConnectionRecordV1, ConnectionRefusal, Connections,
    ConnectorAuthorizerPort, ConnectorOf, SignedIn, signed_out,
};
use crate::definition::ConnectorDefinition;
use crate::in_use::{AskedSignIn, InUse, SignIns};
use crate::sign_in::{SignInCourse, SignInFault};

mod line;

/// Who carries out what is asked.
pub type Authorizer = Arc<dyn ConnectorAuthorizerPort>;

/// What was asked and is not over yet.
#[derive(Debug, Default)]
pub struct ConnectorAccounts {
    sign_ins: SignIns,
    line: SignInLine,
    /// The sign-outs that are not over yet.
    outs: Vec<Out>,
    /// Those the user signed out of last, or changed the account of, without a word of the service that it took back what
    /// it gave before.
    unconfirmed: HashSet<ConnectorOf>,
}

/// A sign-in, ready to be asked of the user.
pub struct PendingSignIn {
    by: Authorizer,
    place: Place,
    asked: AskedSignIn,
    request: AuthorizationRequest,
}

/// The way out of a connector the user is signed in to, ready to be taken.
pub struct PendingSignOut {
    by: Authorizer,
    place: Place,
    request: AuthorizationRequest,
    /// Its name is another's by now.
    is_anothers: Arc<AtomicBool>,
}

/// A sign-out as whoever gives names away knows of it, for as long as somebody is at it.
#[derive(Debug)]
struct Out {
    name: String,
    project: Option<CanonicalDirectory>,
    of: ConnectorOf,
    is_anothers: Weak<AtomicBool>,
}

/// What was carried out, on its way to the ledger.
pub struct AccountDone {
    carried_out: CarriedOut,
    of: ConnectorOf,
    /// The sign-in, and the account it came to. `None` once nobody is signed in any more.
    signed_in: Option<(AskedSignIn, AuthorizedAccount)>,
    /// The service is done with it as well. One may have to hear of a sign-out yet.
    is_confirmed: bool,
}

/// What became of the account with one connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountChange {
    pub of: ConnectorOf,
    /// What the ledger has to know of it: nothing of a connector the user wrote, whose sign-in the engine alone keeps.
    pub records: Vec<ConnectionRecordV1>,
    /// The user signed out.
    pub is_out: bool,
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
    /// The user wants to sign in as `request` says to a connector that `is_allowed` to run or not. The one that waits for
    /// them ends as cancelled.
    pub fn sign_in(&mut self, by: Authorizer, request: AuthorizationRequest, is_allowed: bool) -> PendingSignIn {
        let AuthorizationRequest { of, name, .. } = request.clone();
        let asked = AskedSignIn { of, name, turn: by.take_turn(), was_allowed: is_allowed };
        self.sign_ins.asked(asked.clone());
        let place = self.stand(&request, false);
        PendingSignIn { by, place, asked, request }
    }

    /// The user wants out of the connector that `request` is about. A sign-in with it that goes on ends as cancelled.
    pub fn sign_out(&mut self, by: Authorizer, request: AuthorizationRequest) -> PendingSignOut {
        if self.sign_ins.end_those_of(&request.of) {
            by.take_turn();
        }
        let is_anothers = Arc::new(AtomicBool::new(false));
        self.outs.push(Out {
            name: request.name.clone(),
            project: request.project.clone(),
            of: request.of.clone(),
            is_anothers: Arc::downgrade(&is_anothers),
        });
        PendingSignOut { by, place: self.stand(&request, true), request, is_anothers }
    }

    /// The connectors of packages have changed, and `called` says which one goes by a name in a project now, if any does. An
    /// engine is asked for a sign-out by the name of the connector alone, and ends what it keeps under that. So nothing
    /// comes of one whose name another has got since, or the same one at another service, however long ago the user signed
    /// in to that. A name nobody has any more is still that of the one that had it.
    pub fn follow_names(&mut self, called: impl Fn(&str, Option<&CanonicalDirectory>) -> Option<Option<ConnectorOf>>) {
        self.outs.retain(|out| {
            let Some(is_anothers) = out.is_anothers.upgrade() else { return false };
            let now = called(&out.name, out.project.as_ref());
            is_anothers.fetch_or(now.is_some_and(|now| now.as_ref() != Some(&out.of)), Ordering::SeqCst);
            true
        });
    }

    fn stand(&self, request: &AuthorizationRequest, is_out: bool) -> Place {
        self.line.stand(Asked { connector: (&request.of).into(), name: request.name.clone(), is_out })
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

    /// Whether the user signed out of the connector last, or changed to another account, without a word of its service that
    /// it took back what it gave before: they may still end the access in their account there. That is so until they do
    /// something about the account again, however the connector is meanwhile.
    pub fn is_unconfirmed(&self, of: &ConnectorOf) -> bool {
        self.unconfirmed.contains(of)
    }

    /// What the ledger has to know of what is `done` as things are `now`, where it has `connected` and calls the connector
    /// `named`, if that is installed. Both are as the ledger has them in the change this goes into: what somebody read of it
    /// before may have been changed since. Nothing of a sign-out after which the user signed in again already.
    pub fn book(
        &mut self,
        done: AccountDone,
        now: &InUse,
        (connected, named): (&Connections, Option<&str>),
        at: UtcTimestamp,
    ) -> Result<Option<AccountChange>, NotBooked> {
        let AccountDone { carried_out, of, signed_in, is_confirmed } = done;
        let Some((asked, account)) = signed_in else {
            return Ok(carried_out.counts().then(|| {
                self.took_back(&of, is_confirmed);
                let records = match &of {
                    ConnectorOf::Package { package, entry, login } => {
                        signed_out(connected.of(package), entry, login, at)
                    }
                    ConnectorOf::Written { .. } => Vec::new(),
                };
                AccountChange { of, records, is_out: true }
            }));
        };
        // The connector may have gone while the user was signing in, or be at another service by now.
        if !self.sign_ins.book(&asked, now) {
            return Err(AuthorizationFailure::Cancelled.into());
        }
        let mut records = Vec::new();
        if let ConnectorOf::Package { package, entry, login } = &of {
            if named != Some(asked.name.as_str()) {
                // The engine keeps it under the name the connector had, and nobody who asks there now finds it.
                return Err(AuthorizationFailure::Cancelled.into());
            }
            let record = ConnectionRecordV1::ready(account, (&package.id, &package.scope), entry, at)?;
            if !record.authorizes(entry, login, at) {
                // An account of another service, or one that is over already, connects nothing.
                return Err(AuthorizationFailure::from(SignInFault::StillWanted).into());
            }
            records.push(connected.renewed(record));
        }
        if !carried_out.counts() {
            return Err(AuthorizationFailure::Cancelled.into());
        }
        self.took_back(&of, is_confirmed);
        Ok(Some(AccountChange { of, records, is_out: false }))
    }

    /// Whether its service took back what the user was signed in with to the connector before is known by now.
    fn took_back(&mut self, of: &ConnectorOf, is_confirmed: bool) {
        if is_confirmed {
            self.unconfirmed.remove(of);
        } else {
            self.unconfirmed.insert(of.clone());
        }
    }
}

impl PendingSignIn {
    /// The connector it is with.
    pub const fn of(&self) -> &ConnectorOf {
        &self.request.of
    }

    /// Waits until whatever was asked of the connector before is over and then for the user, who hears in `course` how
    /// it goes.
    pub fn run(self, course: &SignInCourse) -> Result<AccountDone, AuthorizationFailure> {
        let Self { by, place, asked, request } = self;
        place.wait();
        let SignedIn { account, is_confirmed } = by.authorize_in_turn(asked.turn, &request, course)?;
        let signed_in = Some((asked, account));
        Ok(AccountDone { carried_out: place.carried_out(), of: request.of, signed_in, is_confirmed })
    }
}

impl PendingSignOut {
    /// Signs out once whatever was asked of the connector before is over.
    pub fn run(self) -> Result<AccountDone, AuthorizationFailure> {
        let Self { by, place, request, is_anothers } = self;
        place.wait();
        let is_confirmed = by.sign_out(&request, &|| !is_anothers.load(Ordering::SeqCst))?;
        Ok(AccountDone { carried_out: place.carried_out(), of: request.of, signed_in: None, is_confirmed })
    }
}

impl AccountDone {
    /// The connector it was asked of.
    pub const fn of(&self) -> &ConnectorOf {
        &self.of
    }

    /// Only the engine says how the connector is from now on: no ledger has an account with it.
    pub const fn is_up_to_the_engine(&self) -> bool {
        matches!(self.of, ConnectorOf::Written { .. })
    }
}

impl AccountChange {
    /// Whether `connector` of the package it is about, as that is set up now, asks for a sign-in because the user signed out
    /// of it.
    pub fn leaves(&self, connector: &ConnectorDefinition) -> bool {
        let ConnectorOf::Package { package, .. } = &self.of else { return false };
        self.is_out && ConnectorOf::in_package(package, connector).as_ref() == Some(&self.of)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use codepuppy_contracts::entities::{EngineGeneration, InstallScope, PackageId};
    use codepuppy_contracts::primitives::Sha256Digest;

    use super::*;
    use crate::connection::{ConnectionState, is_signed_in, sign_in_of};
    use crate::definition::{ConnectorEndpoint, ConnectorNeeds, LoginNeed};
    use crate::in_use::ConnectorInUse;
    use crate::key::PackageKey;
    use crate::sign_in::SignInFailure;
    use crate::standing::{Seen, Works};
    use crate::start::Starts;
    use crate::written::{WrittenConnectors, WrittenWord};

    const NOON: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_798_718_400_000);

    /// A user who signs in with every service that asks, for as long as it is their turn.
    #[derive(Default)]
    struct User {
        turn: AtomicU64,
        /// What becomes of the next ways out instead of a confirmed one, the last one first.
        outs: Mutex<Vec<Result<bool, SignInFailure>>>,
        /// The service does not confirm that it took back what they were signed in with before.
        is_unconfirmed: AtomicBool,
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
        ) -> Result<SignedIn, AuthorizationFailure> {
            if self.turn.load(Ordering::SeqCst) != turn {
                return Err(AuthorizationFailure::Cancelled);
            }
            let service = request.service_id().to_owned();
            let account = AuthorizedAccount {
                handler_id: String::from("mcp-oauth"),
                service_id: service.clone(),
                account_label: request.connector.clone(),
                reuse_key: service,
                expires_at: None,
            };
            Ok(SignedIn { account, is_confirmed: !self.is_unconfirmed.load(Ordering::SeqCst) })
        }

        fn sign_out(
            &self,
            _: &AuthorizationRequest,
            is_still: &dyn Fn() -> bool,
        ) -> Result<bool, AuthorizationFailure> {
            if !is_still() {
                return Err(AuthorizationFailure::Gone);
            }
            Ok(self.outs.lock().unwrap().pop().unwrap_or(Ok(true))?)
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

    fn at(of: &ConnectorDefinition) -> ConnectorOf {
        ConnectorOf::in_package(&package(), of).unwrap()
    }

    fn request(of: &ConnectorDefinition) -> AuthorizationRequest {
        AuthorizationRequest { of: at(of), name: of.name.clone(), project: None, connector: of.name.clone() }
    }

    fn on(connectors: &[&ConnectorDefinition]) -> InUse {
        let on = |of: &&ConnectorDefinition| ConnectorInUse {
            package: package(),
            entry: of.entry_id.clone(),
            name: Some(of.name.clone()),
            setup: Sha256Digest::hash_bytes(b"1"),
            login: sign_in_of(of),
            is_allowed: true,
            waits: false,
        };
        InUse { connectors: connectors.iter().map(on).collect(), ..InUse::default() }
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
            self.accounts.sign_in(by, request(to), true)
        }

        fn signs_out(&mut self, of: &ConnectorDefinition) -> PendingSignOut {
            let by = Arc::<User>::clone(&self.user);
            self.accounts.sign_out(by, request(of))
        }

        fn connected(&self) -> Connections {
            Connections::read(self.ledger.clone())
        }

        /// The ledger takes what is `done`. Whether anything of it counts.
        fn books(&mut self, done: AccountDone, now: &InUse) -> Result<bool, NotBooked> {
            let named = named(&done, now);
            self.books_as(done, now, named.as_deref())
        }

        /// The same where it calls the connector `named`.
        fn books_as(&mut self, done: AccountDone, now: &InUse, named: Option<&str>) -> Result<bool, NotBooked> {
            let connected = self.connected();
            let Some(change) = self.accounts.book(done, now, (&connected, named), NOON)? else { return Ok(false) };
            for record in change.records {
                self.ledger.retain(|(_, row)| ConnectionRecordV1::read(row).unwrap().id() != record.id());
                self.ledger.push((Some(package()), record.to_json()));
            }
            Ok(true)
        }

        fn is_in(&self, connector: &ConnectorDefinition) -> bool {
            is_signed_in(connector, &self.connected().of(&package()), NOON)
        }
    }

    /// What a sign-out takes back goes by the name of its connector alone. Another may have got that name before it has its
    /// turn, and the user may have signed in to that one long ago, which asks nobody for a turn: it is left as it is. Red
    /// before: whoever had the name was signed out.
    #[test]
    fn a_sign_out_ends_with_the_name_of_its_connector_and_not_with_its_package() {
        let (notes, moved) = (connector("notes", "notes"), connector("notes", "elsewhere"));
        let other = {
            let package = PackageKey { id: PackageId::new("acme:other").unwrap(), scope: InstallScope::Global };
            ConnectorOf::in_package(&package, &notes)
        };
        for (now, is_out) in [
            (None, true),
            (Some(Some(at(&notes))), true),
            (Some(other), false),
            (Some(Some(at(&moved))), false),
            // One that runs on this computer, which nobody signs in to.
            (Some(None), false),
        ] {
            let mut desk = Desk::new();
            let out = desk.signs_out(&notes);
            desk.accounts
                .follow_names(|name, project| if (name, project) == ("notes", None) { now.clone() } else { None });
            // It may be gone again: what the engine keeps under the name is not what the user wanted out of.
            desk.accounts.follow_names(|_, _| None);
            let expected = if is_out { None } else { Some(AuthorizationFailure::Gone) };
            assert_eq!(out.run().err(), expected, "{now:?}");
        }
    }

    /// What the connector `done` is of is called as things are `now`.
    fn named(done: &AccountDone, now: &InUse) -> Option<String> {
        let ConnectorOf::Package { entry, .. } = done.of() else { return None };
        now.connectors.iter().find(|on| on.entry == *entry)?.name.clone()
    }

    fn done(pending: PendingSignIn) -> Result<AccountDone, AuthorizationFailure> {
        pending.run(&SignInCourse::default())
    }

    const CANCELLED: NotBooked = NotBooked::Authorization(AuthorizationFailure::Cancelled);

    #[test]
    fn a_finished_sign_in_counts_once_and_only_while_its_connector_is_at_that_service() {
        let (notes, moved) = (connector("mcp:notes", "notes"), connector("mcp:notes", "elsewhere"));
        let renamed = ConnectorDefinition { name: String::from("mcp:notes-1"), ..notes.clone() };
        for (what, now, counts) in [
            ("it is as it was", on(&[&notes]), Ok(true)),
            ("it is at another service", on(&[&moved]), Err(CANCELLED)),
            ("the user calls one of theirs so", on(&[&renamed]), Err(CANCELLED)),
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

    /// The ledger has the other name of the connector already, and whoever books has not read that yet.
    #[test]
    fn a_finished_sign_in_counts_only_under_the_name_the_ledger_has_for_its_connector() {
        let notes = connector("mcp:notes", "notes");
        let now = on(&[&notes]);
        for (named, counts) in
            [(Some("notes-1"), Err(CANCELLED)), (None, Err(CANCELLED)), (Some("mcp:notes"), Ok(true))]
        {
            let mut desk = Desk::new();
            let finished = done(desk.signs_in(&notes)).unwrap();
            assert_eq!(desk.books_as(finished, &now, named), counts, "{named:?}");
            assert_eq!(desk.is_in(&notes), counts.is_ok(), "{named:?}");
        }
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
            desk.accounts.book(out.run().unwrap(), &now, (&connected, Some("mcp:notes")), NOON).unwrap().unwrap()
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
        assert_eq!((kept, desk.is_in(&notes)), (Some(SignInFault::OutOfReach.into()), true));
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
        let is_said = |desk: &Desk, of: &ConnectorDefinition| desk.accounts.is_unconfirmed(&at(of));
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

    /// The key of the account before is as open there as after a sign-out, whoever is signed in by now.
    #[test]
    fn an_account_that_was_changed_is_left_open_where_the_service_did_not_confirm_that_it_took_it_back() {
        let [notes, docs] = [connector("mcp:notes", "notes"), connector("mcp:docs", "docs")];
        let now = on(&[&notes, &docs]);
        let mut desk = Desk::new();
        let changes = |desk: &mut Desk, is_unconfirmed: bool| {
            desk.user.is_unconfirmed.store(is_unconfirmed, Ordering::SeqCst);
            let changed = done(desk.signs_in(&notes)).unwrap();
            assert_eq!(desk.books(changed, &now), Ok(true));
            (desk.is_in(&notes), [&notes, &docs].map(|of| desk.accounts.is_unconfirmed(&at(of))))
        };
        assert_eq!(changes(&mut desk, false), (true, [false; 2]));
        assert_eq!(changes(&mut desk, true), (true, [true, false]));
        // One they give up changes nothing of that, and neither does what becomes of the connector.
        let given_up = desk.signs_in(&notes);
        let by: Authorizer = Arc::<User>::clone(&desk.user);
        desk.accounts.end_all(Some(&by));
        assert_eq!(done(given_up).err(), Some(AuthorizationFailure::Cancelled));
        desk.accounts.end_what_is_over(Some(&by), &on(&[&docs]));
        assert!(desk.accounts.is_unconfirmed(&at(&notes)));
        assert_eq!(changes(&mut desk, false), (true, [false; 2]), "they saw to it again");
    }

    /// The ledger hears nothing of the account with a connector the user wrote, and whoever lists that all of it.
    #[test]
    fn the_account_with_a_connector_the_user_wrote_stands_with_that_and_not_in_the_ledger() {
        let (engine, starts) = (Some(EngineGeneration::new(1)), Starts::default());
        let text = |text: &str| Sha256Digest::hash_bytes(text.as_bytes());
        let is_written = |own: &mut WrittenConnectors, as_: &str| {
            own.now_on(BTreeMap::from([(String::from("docs"), text(as_))]), &starts);
        };
        let mut own = WrittenConnectors::default();
        is_written(&mut own, "one");
        let mut desk = Desk::new();
        let is = |own: &WrittenConnectors, desk: &Desk| {
            let state = &own.states(engine, Works::Unseen, &starts, &desk.accounts)["docs"];
            [state.wants_sign_in(None), state.is_signed_in, state.is_unconfirmed]
        };
        let books = |own: &mut WrittenConnectors, desk: &mut Desk, done: AccountDone| {
            let (now, connected) = (InUse { written: own.on().clone(), ..InUse::default() }, desk.connected());
            assert!(done.is_up_to_the_engine());
            let change = desk.accounts.book(done, &now, (&connected, None), NOON)?.expect("it counts");
            assert_eq!(change.records, []);
            own.account_changed(&change, engine);
            Ok::<_, NotBooked>(())
        };
        let signs_in = |own: &WrittenConnectors, desk: &mut Desk| {
            let by = Arc::<User>::clone(&desk.user);
            done(desk.accounts.sign_in(by, own.account("docs").unwrap(), true)).unwrap()
        };

        let seen = Seen { by: engine, revision: text("one"), works: Works::NeedsSignIn };
        assert!(own.hear("docs", WrittenWord { seen, is_signed_in: Some(false) }, engine));
        assert_eq!((is(&own, &desk), own.account("search")), ([true, false, false], None));
        let finished = signs_in(&own, &mut desk);
        books(&mut own, &mut desk, finished).unwrap();
        assert_eq!(is(&own, &desk), [false, true, false]);

        // The service does not confirm that they are out.
        desk.user.outs.lock().unwrap().push(Ok(false));
        let by = Arc::<User>::clone(&desk.user);
        let out = desk.accounts.sign_out(by, own.account("docs").unwrap()).run().unwrap();
        books(&mut own, &mut desk, out).unwrap();
        assert_eq!(is(&own, &desk), [true, false, true]);

        // It is written anew while they sign in: that may be another service.
        let finished = signs_in(&own, &mut desk);
        is_written(&mut own, "two");
        assert_eq!(books(&mut own, &mut desk, finished), Err(CANCELLED));
        assert_eq!(is(&own, &desk), [false; 3]);
        let finished = signs_in(&own, &mut desk);
        books(&mut own, &mut desk, finished).unwrap();
        assert_eq!(is(&own, &desk), [false, true, false]);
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
