//! What becomes of an install that is asked for (writers `mcp-governance`, `packages-ledger`): [`decide_install`] gives
//! the page and a chat that ask for the same package the same answer. How a package stands once it is installed is in
//! [`crate::standing`].

use codepuppy_contracts::entities::{CanonicalDirectory, PackageId};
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
/// one, for all of them. Two that are about the same are one install, whoever asks for it and wherever.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InstallSubject {
    pub id: PackageId,
    pub digest: Sha256Digest,
    pub project: Option<CanonicalDirectory>,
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
