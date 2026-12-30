//! Custody state of sealed package credentials (I-44).
//!
//! One [`PackageSecrets`] holds the single state of every committed, enabled package's secret
//! reference: waiting to be opened ([`SecretState::ToOpen`]), opened and authenticated
//! ([`SecretState::Open`]), waiting on an unavailable key store
//! ([`SecretState::WaitingForKeyStore`]) or on a file that cannot be read for now
//! ([`SecretState::Closed`]), or unreadable/unsealed ([`SecretState::Unreadable`]).
//!
//! Rules enforced here:
//! * The same reference keeps what was already opened.
//! * A key-store outage or a closed file replaces nothing by less: opened entries stay open, and those
//!   that wait stay eligible for the next [`PackageSecrets::plan`].
//! * An outcome for a reference that changed or was turned off meanwhile is dropped.
//! * A package that is switched off is neither tracked nor planned.
//! * One look plans every pending or waiting reference in a single batch so the key store is
//!   touched at most once.

use std::collections::{BTreeMap, HashMap};

use codepuppy_contracts::primitives::Redacted;

use crate::key::PackageKey;

/// Largest raw package credential value accepted (64 KiB, counted before sealing).
pub const MAX_SECRET_BYTES: usize = 64 * 1024;

/// One credential of an installed package, under the path that package names it by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageCredential {
    pub path: String,
    /// The package that is given it, by the name of the folder its credentials are in.
    pub package: String,
    pub value: Redacted<String>,
}

/// What the ledger committed for one package: its key, whether it is on, and its secret references.
#[derive(Clone, Debug)]
pub struct CommittedSecrets<'a> {
    pub key: PackageKey,
    pub is_on: bool,
    pub refs: &'a BTreeMap<String, String>,
}

/// One enabled package's secret reference that needs to be read and opened from storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretNeed {
    pub key: PackageKey,
    pub entry: String,
    pub reference: String,
}

/// The one state of a committed, enabled package's secret reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretState {
    /// Committed and enabled, not yet read and opened.
    ToOpen,
    /// Opened and authenticated for this package, scope, and entry.
    Open(PackageCredential),
    /// Key store did not answer; retries on the next look while preserving already-opened entries.
    WaitingForKeyStore,
    /// Its file could not be read for now. It is there, and the next look reads it again.
    Closed,
    /// Path refused, missing, unsealed, or failed authentication; not retried until reference changes.
    Unreadable,
}

/// Outcome of opening one [`PackageSecrets::plan`] batch against storage and the key store: where each planned need is
/// now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecretOutcome {
    /// Read, opened and authenticated.
    pub opened: Vec<(SecretNeed, PackageCredential)>,
    /// Refused by its path, not there, or not sealed for what it is asked for.
    pub unreadable: Vec<SecretNeed>,
    /// Its file could not be read for now.
    pub closed: Vec<SecretNeed>,
    /// Well-formed and sealed, and the key store did not answer.
    pub waiting: Vec<SecretNeed>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SecretEntry {
    reference: String,
    state: SecretState,
}

/// Single state-machine owner for the custody state of every enabled package's secret references.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageSecrets {
    entries: HashMap<PackageKey, BTreeMap<String, SecretEntry>>,
}

/// Read-only view of one package's secret states.
#[derive(Clone, Copy, Debug)]
pub struct PackageSecretView<'a> {
    entries: Option<&'a BTreeMap<String, SecretEntry>>,
}

impl<'a> PackageSecretView<'a> {
    /// Current state of `entry`, or `None` when the package is off or has no committed ref.
    pub fn state(&self, entry: &str) -> Option<&'a SecretState> {
        self.entries?.get(entry).map(|held| &held.state)
    }

    /// Whether the page renders `entry` as hidden (opened, or there and not to be had yet or for now) rather
    /// than missing.
    pub fn is_hidden(&self, entry: &str) -> bool {
        use SecretState::{Closed, Open, ToOpen, WaitingForKeyStore};
        matches!(self.state(entry), Some(Open(_) | ToOpen | WaitingForKeyStore | Closed))
    }

    /// Whether `entry` is there and the key store has not answered yet: it is not to be used, and nobody can call it
    /// missing.
    pub fn is_being_read(&self, entry: &str) -> bool {
        self.state(entry) == Some(&SecretState::ToOpen)
    }

    /// Secret ids that are opened and ready for connectors and the engine.
    pub fn open_ids(&self) -> impl Iterator<Item = &'a String> + Clone + use<'a> {
        self.entries
            .into_iter()
            .flat_map(|entries| entries.iter())
            .filter_map(|(id, entry)| matches!(entry.state, SecretState::Open(_)).then_some(id))
    }

    /// Opened credentials of this package, ready to be handed to the engine.
    pub fn open_credentials(&self) -> impl Iterator<Item = &'a PackageCredential> + use<'a> {
        self.entries.into_iter().flat_map(|entries| entries.values()).filter_map(|entry| match &entry.state {
            SecretState::Open(credential) => Some(credential),
            _ => None,
        })
    }

    /// Whether no secret entries are currently tracked for this package.
    pub fn is_empty(&self) -> bool {
        self.entries.is_none_or(BTreeMap::is_empty)
    }
}

impl PackageSecrets {
    /// Aligns tracked secret states with what is committed and on.
    ///
    /// Packages that are off (or removed) are dropped and never planned. For packages that are on,
    /// an unchanged reference keeps its current state (so already-opened keys stay open and
    /// waiting keys keep reporting the outage); any new or changed reference enters
    /// [`SecretState::ToOpen`].
    pub fn follow<'a>(&mut self, committed: impl IntoIterator<Item = CommittedSecrets<'a>>) {
        let mut next = HashMap::new();
        for package in committed {
            if !package.is_on {
                continue;
            }
            let previous = self.entries.get(&package.key);
            let mut kept = BTreeMap::new();
            for (entry, reference) in package.refs {
                let state = previous
                    .and_then(|entries| entries.get(entry))
                    .filter(|held| held.reference == *reference)
                    .map_or(SecretState::ToOpen, |held| held.state.clone());
                kept.insert(entry.clone(), SecretEntry { reference: reference.clone(), state });
            }
            if !kept.is_empty() {
                next.insert(package.key, kept);
            }
        }
        self.entries = next;
    }

    /// Returns every enabled secret reference that still needs opening (never opened, waiting on an
    /// unavailable key store or on its file) as one batch, so a look touches the key store at most once.
    pub fn plan(&self) -> Vec<SecretNeed> {
        use SecretState::{Closed, ToOpen, WaitingForKeyStore};
        self.needs(|state| matches!(state, ToOpen | WaitingForKeyStore | Closed))
    }

    /// Of [`Self::plan`] what nobody was asked for: committed or switched on while the key store was asked for
    /// something else, or for what stood in its place then.
    pub fn plan_unasked(&self) -> Vec<SecretNeed> {
        self.needs(|state| *state == SecretState::ToOpen)
    }

    fn needs(&self, is_due: impl Fn(&SecretState) -> bool) -> Vec<SecretNeed> {
        let mut items = Vec::new();
        for (key, entries) in &self.entries {
            for (entry, held) in entries.iter().filter(|(_, held)| is_due(&held.state)) {
                items.push(SecretNeed { key: key.clone(), entry: entry.clone(), reference: held.reference.clone() });
            }
        }
        items
    }

    /// Applies the outcome of a [`plan`](Self::plan) batch.
    ///
    /// Answers for packages that were turned off or references that changed meanwhile are dropped.
    /// An already-opened entry for the same reference is never replaced by a lesser state.
    pub fn settle(&mut self, outcome: SecretOutcome) {
        let mut transition = |need: SecretNeed, next: SecretState| {
            let Some(entry) = self
                .entries
                .get_mut(&need.key)
                .and_then(|entries| entries.get_mut(&need.entry))
                .filter(|entry| entry.reference == need.reference)
            else {
                return;
            };
            if matches!(entry.state, SecretState::Open(_)) && !matches!(next, SecretState::Open(_)) {
                return;
            }
            entry.state = next;
        };
        let SecretOutcome { opened, unreadable, closed, waiting } = outcome;
        opened.into_iter().for_each(|(need, credential)| transition(need, SecretState::Open(credential)));
        unreadable.into_iter().for_each(|need| transition(need, SecretState::Unreadable));
        closed.into_iter().for_each(|need| transition(need, SecretState::Closed));
        waiting.into_iter().for_each(|need| transition(need, SecretState::WaitingForKeyStore));
    }

    /// State view of one package's secrets.
    pub fn of(&self, package: &PackageKey) -> PackageSecretView<'_> {
        PackageSecretView { entries: self.entries.get(package) }
    }

    /// Whether any enabled package secret is currently waiting on an unavailable key store.
    pub fn has_waiting(&self) -> bool {
        self.has(&SecretState::WaitingForKeyStore)
    }

    /// Whether the file of any enabled package secret could not be read for now.
    pub fn has_closed(&self) -> bool {
        self.has(&SecretState::Closed)
    }

    fn has(&self, state: &SecretState) -> bool {
        self.entries.values().flat_map(BTreeMap::values).any(|entry| entry.state == *state)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};

    use super::*;

    fn key(id: &str) -> PackageKey {
        PackageKey { id: PackageId::new(id).unwrap(), scope: InstallScope::Global }
    }

    fn project_key(id: &str, project: &str) -> PackageKey {
        PackageKey {
            id: PackageId::new(id).unwrap(),
            scope: InstallScope::Project { project_id: ProjectId::new(project).unwrap() },
        }
    }

    fn refs(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(id, reference)| ((*id).to_owned(), (*reference).to_owned())).collect()
    }

    fn need(pkg: &PackageKey, entry: &str, reference: &str) -> SecretNeed {
        SecretNeed { key: pkg.clone(), entry: entry.to_owned(), reference: reference.to_owned() }
    }

    fn cred(reference: &str, package: &str, value: &str) -> PackageCredential {
        let path = reference.strip_prefix("{file:").and_then(|s| s.strip_suffix('}')).unwrap_or(reference);
        PackageCredential { path: path.to_owned(), package: package.to_owned(), value: Redacted::new(value.to_owned()) }
    }

    #[test]
    fn same_reference_keeps_what_was_opened_and_skips_replanning() {
        let alpha = key("acme:alpha");
        let refs_a = refs(&[("token", "{file:/store/a/tx1/token}")]);
        let mut secrets = PackageSecrets::default();

        secrets.follow([CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a }]);
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::ToOpen));
        assert!(secrets.of(&alpha).is_being_read("token") && !secrets.of(&alpha).is_being_read("other"));
        let batch = secrets.plan();
        assert_eq!(batch, vec![need(&alpha, "token", "{file:/store/a/tx1/token}")]);

        let opened = cred("{file:/store/a/tx1/token}", "a", "FAKE-val-1");
        secrets.settle(SecretOutcome { opened: vec![(batch[0].clone(), opened.clone())], ..Default::default() });
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::Open(opened.clone())));
        assert!(secrets.of(&alpha).is_hidden("token") && !secrets.of(&alpha).is_being_read("token"));
        assert!(secrets.plan().is_empty(), "already-opened reference must not be planned again");

        // Following the exact same committed reference keeps the opened credential without replanning.
        secrets.follow([CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a }]);
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::Open(opened)));
        assert!(secrets.plan().is_empty());

        // Changing the reference drops the old credential and plans the new reference.
        let refs_a2 = refs(&[("token", "{file:/store/a/tx2/token}")]);
        secrets.follow([CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a2 }]);
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::ToOpen));
        assert_eq!(secrets.of(&alpha).open_credentials().count(), 0);
        assert_eq!(secrets.plan(), vec![need(&alpha, "token", "{file:/store/a/tx2/token}")]);
    }

    #[test]
    fn outage_replaces_nothing_by_less_and_retries_waiting_entries_on_next_plan() {
        let alpha = key("acme:alpha");
        let beta = key("acme:beta");
        let refs_a = refs(&[("token", "{file:/store/a/tx1/token}")]);
        let refs_b = refs(&[("token", "{file:/store/b/tx1/token}"), ("bad", "{file:/elsewhere/bad}")]);
        let mut secrets = PackageSecrets::default();

        // Alpha opens cleanly first.
        secrets.follow([CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a }]);
        let alpha_need = need(&alpha, "token", "{file:/store/a/tx1/token}");
        let alpha_cred = cred("{file:/store/a/tx1/token}", "a", "FAKE-alpha");
        secrets.settle(SecretOutcome { opened: vec![(alpha_need.clone(), alpha_cred.clone())], ..Default::default() });

        // Beta turns on while key store is unavailable: only beta's entries are planned.
        secrets.follow([
            CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a },
            CommittedSecrets { key: beta.clone(), is_on: true, refs: &refs_b },
        ]);
        let batch = secrets.plan();
        assert_eq!(batch.len(), 2);
        assert!(batch.iter().all(|item| item.key == beta), "alpha must not be re-planned");

        let beta_need = need(&beta, "token", "{file:/store/b/tx1/token}");
        let bad_need = need(&beta, "bad", "{file:/elsewhere/bad}");
        // Even if an outage outcome also named alpha, alpha stays Open (never replaced by less).
        secrets.settle(SecretOutcome {
            waiting: vec![alpha_need, beta_need.clone()],
            unreadable: vec![bad_need],
            ..Default::default()
        });
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::Open(alpha_cred.clone())));
        assert_eq!(secrets.of(&beta).state("token"), Some(&SecretState::WaitingForKeyStore));
        assert_eq!(secrets.of(&beta).state("bad"), Some(&SecretState::Unreadable));
        assert!(secrets.has_waiting());
        assert!(secrets.of(&beta).is_hidden("token"), "waiting key stays hidden on the page");
        assert!(!secrets.of(&beta).is_hidden("bad"), "unreadable key shows as missing");
        assert!(["token", "bad"].iter().all(|id| !secrets.of(&beta).is_being_read(id)), "both were asked for");
        assert_eq!(secrets.of(&beta).open_ids().count(), 0, "waiting key is not yet open for connectors");

        // Another follow with the same refs preserves alpha Open and beta WaitingForKeyStore.
        secrets.follow([
            CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a },
            CommittedSecrets { key: beta.clone(), is_on: true, refs: &refs_b },
        ]);
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::Open(alpha_cred.clone())));
        assert_eq!(secrets.of(&beta).state("token"), Some(&SecretState::WaitingForKeyStore));
        assert!(secrets.has_waiting());

        // Next plan retries ONLY beta's waiting entry (not alpha Open, not beta Unreadable).
        assert_eq!(secrets.plan(), vec![beta_need.clone()]);

        // Key store returns: beta opens and outage clears.
        let beta_cred = cred("{file:/store/b/tx1/token}", "b", "FAKE-beta");
        secrets.settle(SecretOutcome { opened: vec![(beta_need, beta_cred.clone())], ..Default::default() });
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::Open(alpha_cred)));
        assert_eq!(secrets.of(&beta).state("token"), Some(&SecretState::Open(beta_cred)));
        assert!(!secrets.has_waiting());
        assert!(secrets.plan().is_empty());
    }

    #[test]
    fn answer_for_a_reference_that_changed_or_went_off_meanwhile_is_dropped() {
        let alpha = key("acme:alpha");
        let beta = key("acme:beta");
        let refs_a1 = refs(&[("token", "{file:/store/a/tx1/token}")]);
        let refs_a2 = refs(&[("token", "{file:/store/a/tx2/token}")]);
        let refs_b = refs(&[("token", "{file:/store/b/tx1/token}")]);
        let mut secrets = PackageSecrets::default();

        secrets.follow([
            CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a1 },
            CommittedSecrets { key: beta.clone(), is_on: true, refs: &refs_b },
        ]);
        let stale_a = need(&alpha, "token", "{file:/store/a/tx1/token}");
        let stale_b = need(&beta, "token", "{file:/store/b/tx1/token}");

        // Meanwhile alpha's reference changes and beta is switched off.
        secrets.follow([
            CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a2 },
            CommittedSecrets { key: beta.clone(), is_on: false, refs: &refs_b },
        ]);

        // Stale outcomes for old refs are completely dropped, whatever they say.
        secrets.settle(SecretOutcome {
            opened: vec![
                (stale_a.clone(), cred("{file:/store/a/tx1/token}", "a", "FAKE-stale-a")),
                (stale_b.clone(), cred("{file:/store/b/tx1/token}", "b", "FAKE-stale-b")),
            ],
            ..Default::default()
        });
        let (closed, waiting) = (vec![stale_a.clone()], vec![stale_a]);
        secrets.settle(SecretOutcome { waiting, closed, unreadable: vec![stale_b], ..Default::default() });

        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::ToOpen));
        assert!(secrets.of(&beta).is_empty());
        assert!(!secrets.has_waiting());
        assert_eq!(secrets.plan(), vec![need(&alpha, "token", "{file:/store/a/tx2/token}")]);
        assert_eq!(secrets.plan_unasked(), secrets.plan(), "nobody was asked for what took its place");
    }

    #[test]
    fn off_package_is_dropped_and_never_planned_until_switched_back_on() {
        let alpha = key("acme:alpha");
        let off = key("acme:off");
        let refs_a = refs(&[("token", "{file:/store/a/tx1/token}")]);
        let refs_off = refs(&[("secret", "{file:/store/off/tx1/secret}")]);
        let mut secrets = PackageSecrets::default();

        secrets.follow([
            CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_a },
            CommittedSecrets { key: off.clone(), is_on: false, refs: &refs_off },
        ]);
        assert_eq!(secrets.plan(), vec![need(&alpha, "token", "{file:/store/a/tx1/token}")]);
        assert!(secrets.of(&off).is_empty());

        // Switching alpha off drops its opened credential and clears any waiting state.
        let alpha_need = need(&alpha, "token", "{file:/store/a/tx1/token}");
        secrets.settle(SecretOutcome {
            opened: vec![(alpha_need, cred("{file:/store/a/tx1/token}", "a", "FAKE-alpha"))],
            ..Default::default()
        });
        assert_eq!(secrets.of(&alpha).open_credentials().count(), 1);
        secrets.follow([
            CommittedSecrets { key: alpha.clone(), is_on: false, refs: &refs_a },
            CommittedSecrets { key: off.clone(), is_on: false, refs: &refs_off },
        ]);
        assert!(secrets.of(&alpha).is_empty());
        assert!(secrets.plan().is_empty());

        // Switching off back on schedules it to open.
        secrets.follow([CommittedSecrets { key: off.clone(), is_on: true, refs: &refs_off }]);
        assert_eq!(secrets.of(&off).state("secret"), Some(&SecretState::ToOpen));
        assert_eq!(secrets.plan(), vec![need(&off, "secret", "{file:/store/off/tx1/secret}")]);
    }

    #[test]
    fn one_look_plans_all_pending_and_waiting_entries_across_packages_in_one_batch() {
        let global = key("acme:one");
        let scoped = project_key("acme:one", "proj-1");
        let refs_g = refs(&[("a", "{file:/store/g/tx1/a}"), ("b", "{file:/store/g/tx1/b}")]);
        let refs_p = refs(&[("a", "{file:/store/p/tx1/a}"), ("c", "{file:/store/p/tx1/c}")]);
        let mut secrets = PackageSecrets::default();

        secrets.follow([
            CommittedSecrets { key: global.clone(), is_on: true, refs: &refs_g },
            CommittedSecrets { key: scoped.clone(), is_on: true, refs: &refs_p },
        ]);
        let batch = secrets.plan();
        assert_eq!(batch.len(), 4, "all four entries across both scopes are returned in one batch");

        // Opening one while the rest waits for its file or for the key store yields one batch of the remaining three.
        let mut rest = batch.clone();
        let first = rest.remove(0);
        let opened = vec![(first.clone(), cred(&first.reference, "g", "FAKE-1"))];
        let closed = vec![rest.remove(0)];
        secrets.settle(SecretOutcome { opened, closed, waiting: rest, ..Default::default() });
        assert!(secrets.has_closed() && secrets.has_waiting());
        let retry_batch = secrets.plan();
        assert_eq!(retry_batch.len(), 3);
        assert!(!retry_batch.contains(&first));
        assert!(secrets.plan_unasked().is_empty(), "it was asked for all of them");
    }

    #[test]
    fn unreadable_reference_is_not_hidden_not_open_and_not_replanned_until_reference_changes() {
        let alpha = key("acme:alpha");
        let refs_bad = refs(&[("token", "{file:/store/a/tx1/unsealed}")]);
        let refs_good = refs(&[("token", "{file:/store/a/tx2/sealed}")]);
        let mut secrets = PackageSecrets::default();

        secrets.follow([CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_bad }]);
        let bad = need(&alpha, "token", "{file:/store/a/tx1/unsealed}");
        secrets.settle(SecretOutcome { unreadable: vec![bad], ..Default::default() });

        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::Unreadable));
        assert!(!secrets.of(&alpha).is_hidden("token"));
        assert_eq!(secrets.of(&alpha).open_ids().count(), 0);
        assert!(!secrets.has_waiting());
        assert!(secrets.plan().is_empty());

        // Reloading with the same broken reference does not spin re-reading it.
        secrets.follow([CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_bad }]);
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::Unreadable));
        assert!(secrets.plan().is_empty());

        // Saving a replacement reference transitions it back to ToOpen.
        secrets.follow([CommittedSecrets { key: alpha.clone(), is_on: true, refs: &refs_good }]);
        assert_eq!(secrets.of(&alpha).state("token"), Some(&SecretState::ToOpen));
        assert_eq!(secrets.plan(), vec![need(&alpha, "token", "{file:/store/a/tx2/sealed}")]);
    }
}
