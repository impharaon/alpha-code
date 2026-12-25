//! How far the word of the user for an installation goes (BR-09).
//!
//! Its card names the folders it writes, and the word opens them for the one run of that call. Nothing of it is left
//! for another command, another engine or another account. It counts again only where the user meant it to: for the
//! same command in the same chat while that has not worked, and for an account that allowed it for good, as long as its
//! rule stands. By which of them a call without a card runs, the extension of the engine says; the folders are looked
//! up here, and one nobody was shown stays closed.

use std::collections::{BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::free_writes::OpenPlace;
use crate::rules::AccountPartition;

/// One call of a tool, by the session, the message and the call the engine names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub session: String,
    pub message: String,
    pub call: String,
}

/// What the user was shown of the installations of one engine, for as long as it runs.
#[derive(Debug, Default)]
pub struct ShownPlaces(VecDeque<Shown>);

#[derive(Debug)]
struct Shown {
    call: ToolCall,
    places: Vec<OpenPlace>,
    has_run: bool,
}

impl ShownPlaces {
    /// `call` writes `places` when it runs, and nobody else has to be asked for them. Its card may be drawn again until
    /// then.
    pub fn show(&mut self, call: ToolCall, places: Vec<OpenPlace>) {
        /// Nobody goes on with an earlier call than that.
        const CALLS: usize = 256;
        if self.0.iter().any(|shown| shown.call == call && shown.has_run) {
            return;
        }
        self.0.retain(|shown| shown.call != call);
        self.0.push_back(Shown { call, places, has_run: false });
        while self.0.len() > CALLS {
            self.0.pop_front();
        }
    }

    /// The places that open for `call`, which runs now. It does that once: whoever shows it again gets none.
    pub fn open_for(&mut self, call: &ToolCall) -> Vec<OpenPlace> {
        let shown = self.0.iter_mut().find(|shown| shown.call == *call && !shown.has_run);
        shown.map_or_else(Vec::new, |shown| {
            shown.has_run = true;
            shown.places.clone()
        })
    }

    /// The places of the calls `before`, which ran and did not do what the user allowed.
    pub fn of_the_tries(&self, before: &[ToolCall]) -> Vec<OpenPlace> {
        let tried = self.0.iter().filter(|shown| shown.has_run && before.contains(&shown.call));
        tried.flat_map(|shown| shown.places.iter().cloned()).collect()
    }
}

/// Where an installation goes that an account allowed for good, as its card named it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedInstall {
    account: String,
    manager: String,
    packages: BTreeSet<String>,
    places: Vec<OpenPlace>,
}

impl AllowedInstall {
    pub fn new(account: &AccountPartition, manager: &str, packages: &[String], places: Vec<OpenPlace>) -> Self {
        let packages = packages.iter().cloned().collect();
        Self { account: account.key().to_owned(), manager: manager.to_owned(), packages, places }
    }

    /// Whether both are the same installation of the same account, wherever it goes.
    pub fn is_that_of(&self, other: &Self) -> bool {
        (&self.account, &self.manager, &self.packages) == (&other.account, &other.manager, &other.packages)
    }

    /// Whether the user saw all of the places of `now` when they allowed this for good.
    pub fn covers(&self, now: &Self) -> bool {
        self.is_that_of(now) && now.places.iter().all(|place| self.places.contains(place))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use codepuppy_contracts::entities::AccountId;

    use super::*;
    use crate::partitions::account_partition;

    fn call(call: &str) -> ToolCall {
        ToolCall { session: "ses_1".into(), message: "msg_1".into(), call: call.into() }
    }

    fn folder(path: &str) -> OpenPlace {
        OpenPlace::Folder(path.into())
    }

    /// `install`, `once`: an answer that comes a second time opens nothing.
    #[test]
    fn what_a_card_showed_opens_for_one_run_and_again_only_for_another_try() {
        let mut shown = ShownPlaces::default();
        let own = vec![folder("/u/npm")];
        shown.show(call("one"), vec![folder("/u/drawn-before")]);
        shown.show(call("one"), own.clone());
        assert_eq!(shown.of_the_tries(&[call("one")]), [], "it has not run");
        assert_eq!(shown.open_for(&call("other")), []);
        assert_eq!(shown.open_for(&call("one")), own);
        assert_eq!(shown.open_for(&call("one")), [], "it runs once");
        shown.show(call("one"), own.clone());
        assert_eq!(shown.open_for(&call("one")), [], "a card that is drawn again brings nothing back");
        assert_eq!(shown.of_the_tries(&[call("one")]), own);
        assert_eq!(shown.of_the_tries(&[call("other")]), []);
    }

    /// `install`, `switchAccount`.
    #[test]
    fn what_one_account_allowed_for_good_is_nothing_another_has_a_say_in() {
        let account = |id: Option<&str>| account_partition(id.map(|id| AccountId::new(id).unwrap()).as_ref());
        let install = |of: Option<&str>, packages: &[&str], places: &[&str]| {
            let packages: Vec<_> = packages.iter().map(|name| (*name).to_owned()).collect();
            AllowedInstall::new(&account(of), "npm", &packages, places.iter().map(|path| folder(path)).collect())
        };
        let allowed = install(Some("one"), &["a", "b"], &["/u/npm", "/u/man"]);
        assert!(allowed.covers(&install(Some("one"), &["b", "a"], &["/u/npm"])));
        for other in [
            install(Some("two"), &["a", "b"], &["/u/npm"]),
            install(None, &["a", "b"], &["/u/npm"]),
            install(Some("one"), &["a"], &["/u/npm"]),
            install(Some("one"), &["a", "b"], &["/u/elsewhere"]),
        ] {
            assert!(!allowed.covers(&other), "{other:?}");
        }
    }
}
