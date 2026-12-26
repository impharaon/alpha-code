//! What becomes of an install that is asked for (writers `mcp-governance`, `packages-ledger`): [`decide_install`] gives
//! the page and a chat that ask for the same package the same answer, and [`InstallAccount`] binds waiting cards and
//! in-flight installs to the account that asked so another account never takes them over or shares their result. How a
//! package stands once it is installed is in [`crate::standing`].

use codepuppy_contracts::entities::{AccountEpoch, CanonicalDirectory, PackageId};
use codepuppy_contracts::primitives::Sha256Digest;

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

/// Binds waiting install cards and running installs to the account epoch that asked for them.
/// When the account changes, everything belonging to an earlier account is gone and stays gone even
/// if that account comes back later.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstallAccount {
    current: Option<AccountEpoch>,
}

impl InstallAccount {
    /// The active account changed to `epoch`. Returns `true` when earlier accounts' waiting cards
    /// and running installs must be dropped.
    pub fn changed(&mut self, epoch: AccountEpoch) -> bool {
        self.current.replace(epoch) != Some(epoch)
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

/// What the user of this app agreed to of an install.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallConsent {
    /// Nothing: a chat asks for it, and a card an engine showed is no agreement this app knows of.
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
    } else if held.is_some_and(|held| held.consent != McpSkillConsentState::Pending) {
        InstallDecision::IsThere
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
