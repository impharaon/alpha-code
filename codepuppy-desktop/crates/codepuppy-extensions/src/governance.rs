//! What becomes of an install that is asked for (writers `mcp-governance`, `packages-ledger`): [`decide_install`] gives
//! the page and a chat that ask for the same package the same answer, and [`InstallAccount`] binds waiting cards and
//! in-flight installs to the account that asked so another account never takes them over or shares their result. How a
//! package stands once it is installed is in [`crate::standing`].

use std::collections::{BTreeSet, HashMap};

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CanonicalDirectory, PackageId};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::definition::PackageDefinition;
use crate::key::PackageKey;

/// Project trust for project-scoped packages; global packages need none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProjectTrustState {
    NotRequired,
    Trusted,
    Denied,
    Undecided,
}

/// Consent for what a package asks to run (host code, remote MCP skills).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum McpSkillConsentState {
    NotRequired,
    Granted,
    Pending,
    Denied,
}

/// What an install is about: the package as the very definition `digest` names, for `project` or, without
/// one, for all of them. Within one account ([`InstallAccount`]), two requests for the same subject are one install.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InstallSubject {
    pub id: PackageId,
    pub digest: Sha256Digest,
    pub project: Option<CanonicalDirectory>,
}

impl InstallSubject {
    /// That of an install of `definition` for `project`, or for all of them.
    pub fn of(definition: &PackageDefinition, project: Option<&CanonicalDirectory>) -> Self {
        Self { id: definition.id.clone(), digest: definition.digest, project: project.cloned() }
    }

    /// Whether a card was about this that calls the definition it is about `shown`, with the name of the hash before
    /// it or without. One that says nothing of it says nothing against it.
    pub fn was_shown(&self, shown: Option<&str>) -> bool {
        shown.is_none_or(|shown| shown == self.digest.to_hex() || shown == self.digest.to_prefixed())
    }
}

/// Whether a waiting card or running install still belongs to the active account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountStanding {
    /// Still owned by the active account and may go on.
    Current,
    /// The account changed or another account asked: this waiting card or install is gone.
    Gone,
}

/// How a new install request relates to one that is already waiting or running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallRelation {
    /// Owned by another account (or already ended by an account change): never join, take over,
    /// or share its result.
    OtherAccount,
    /// The same active account asks for the exact same package definition and project.
    SameInstall,
    /// A different package, definition, or project for the same active account.
    Different,
}

/// Binds waiting install cards and running installs to the account epoch that asked for them,
/// and remembers which account had waiting requests ended by an account change so it is told once
/// when that account comes back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstallAccount {
    current: Option<AccountEpoch>,
    current_identity: Option<AccountId>,
    /// Accounts whose waiting install request(s) ended when the account changed, until told once
    /// after that account comes back.
    ended_for: BTreeSet<Option<AccountId>>,
}

impl InstallAccount {
    /// The active account changed to `epoch` (from `previous` to `current`). `had_waiting` is true
    /// when at least one waiting install card belonged to an earlier account and was ended by this
    /// change. Returns `true` when earlier accounts' waiting cards and running installs must be dropped.
    pub fn changed(
        &mut self,
        epoch: AccountEpoch,
        previous: Option<AccountId>,
        current: Option<AccountId>,
        had_waiting: bool,
    ) -> bool {
        if self.current == Some(epoch) {
            return false;
        }
        let departed = self.current_identity.clone().or(previous);
        self.current = Some(epoch);
        self.current_identity = current;
        if had_waiting && departed != self.current_identity {
            self.ended_for.insert(departed);
        }
        true
    }

    /// Whether the active account should be told that its earlier waiting install request ended.
    pub fn has_ended_notice(&self) -> bool {
        self.ended_for.contains(&self.current_identity)
    }

    /// Consumes the ended-by-account-change notice for the active account so it is shown once.
    pub fn take_ended_notice(&mut self) -> bool {
        self.ended_for.remove(&self.current_identity)
    }

    /// Whether an operation started under `owner` still counts for the active account.
    pub const fn standing(&self, owner: AccountEpoch) -> AccountStanding {
        match self.current {
            Some(current) if current.get() != owner.get() => AccountStanding::Gone,
            _ => AccountStanding::Current,
        }
    }

    /// Whether `caller` asking for `subject` shares one install with a waiting card or running
    /// install owned by `(owner, held)`.
    pub fn relation(
        &self,
        caller: AccountEpoch,
        subject: &InstallSubject,
        owner: AccountEpoch,
        held: &InstallSubject,
    ) -> InstallRelation {
        if self.standing(owner) == AccountStanding::Gone || caller != owner {
            return InstallRelation::OtherAccount;
        }
        if subject == held { InstallRelation::SameInstall } else { InstallRelation::Different }
    }

    /// Whether `caller` may confirm or continue a waiting card owned by `owner`.
    pub const fn may_confirm(&self, caller: AccountEpoch, owner: AccountEpoch) -> AccountStanding {
        if matches!(self.standing(owner), AccountStanding::Gone) || caller.get() != owner.get() {
            AccountStanding::Gone
        } else {
            AccountStanding::Current
        }
    }
}

/// Generation counter of how many times a package has been removed in this host session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RemovalStamp(u32);

/// Records removals per package so both ordinary installs/updates and foreign imports decide
/// "was this package removed since this install was asked?" from one place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemovalTracker {
    generations: HashMap<PackageKey, RemovalStamp>,
}

impl RemovalTracker {
    /// Records that the user removed `key`.
    pub fn record_removal(&mut self, key: PackageKey) {
        let entry = self.generations.entry(key).or_default();
        entry.0 = entry.0.wrapping_add(1);
    }

    /// Captures `key`'s removal generation when an install or update is asked for.
    pub fn stamp(&self, key: &PackageKey) -> RemovalStamp {
        self.generations.get(key).copied().unwrap_or_default()
    }

    /// Whether the user removed `key` after `asked_at` was captured.
    pub fn removed_since(&self, key: &PackageKey, asked_at: RemovalStamp) -> bool {
        self.stamp(key) != asked_at
    }
}

/// What the user of this app agreed to of an install.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallConsent {
    /// Nothing: an engine asks for it, and the user allowed it on no card of this app.
    None,
    /// The package, by asking for it here. They were not told that it runs code of its own.
    Package,
    /// The definition they were shown, with the code it runs (ADR-040#host-code).
    Definition,
}

/// What of a package is committed for the projects an install is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldPackage {
    /// The definition it is installed as.
    pub digest: Sha256Digest,
    pub consent: McpSkillConsentState,
    /// Whether the engines go by it as it is now.
    pub is_published: bool,
}

/// The facts an install is decided by, when it is asked for and once more when it is committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallInputs {
    pub digest: Sha256Digest,
    /// Whether its code runs inside the engine.
    pub runs_code: bool,
    pub consent: InstallConsent,
    /// The catalog took the package back, or nobody vouches for that catalog any more.
    pub withdrawn: bool,
    /// The user removed the package after they agreed to this.
    pub removed_since: bool,
    pub held: Option<HeldPackage>,
}

/// How an install goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallDecision {
    Withdrawn,
    /// It is installed as it is asked for. Nothing changes: neither a switch the user turned nor a trip of
    /// its code is undone by asking for it again.
    IsThere,
    /// It is installed as it is asked for, but no engine could be told so far: nobody hears that it is there.
    Unpublished,
    /// The user wants it gone.
    Removed,
    /// The user is shown it first.
    AsksUser,
    Goes,
}

/// Decides an install that was asked for. What a user agreed to before it was on its way may have changed
/// by the time it could be committed, so it is asked at both ends.
pub fn decide_install(inputs: &InstallInputs) -> InstallDecision {
    let held = inputs.held.filter(|held| held.digest == inputs.digest);
    let agreed = match inputs.consent {
        InstallConsent::None => false,
        InstallConsent::Package => !inputs.runs_code,
        InstallConsent::Definition => true,
    };
    if inputs.withdrawn {
        InstallDecision::Withdrawn
    } else if let Some(held) = held.filter(|held| held.consent != McpSkillConsentState::Pending) {
        if held.is_published { InstallDecision::IsThere } else { InstallDecision::Unpublished }
    } else if inputs.removed_since {
        InstallDecision::Removed
    } else if agreed {
        InstallDecision::Goes
    } else {
        InstallDecision::AsksUser
    }
}

#[cfg(test)]
mod tests;
