//! A picture the assistant has the cloud make, as its chat shows it: what it was asked to show, and what came of it.

use codepuppy_contracts::entities::RequestId;
use codepuppy_contracts::primitives::Sha256Digest;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadePicture {
    /// What was asked for, in the words of the assistant.
    pub prompt: String,
    pub outcome: PictureOutcome,
}

/// Only what the call itself says. One nobody knows the end of is no picture: whether it was paid for is not known,
/// and nobody is told to ask for it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PictureOutcome {
    /// The cloud is at it.
    Asked,
    /// It was saved, and compared with the one the cloud has.
    Saved {
        /// The whole path.
        path: String,
        digest: Sha256Digest,
        pixels: Option<(u32, u32)>,
    },
    /// It was paid for and did not get onto this computer then. The cloud keeps it, and it is fetched again for nothing.
    Kept {
        request: RequestId,
        why: NotSaved,
        /// What was said of it, which names it as the cloud does.
        said: String,
        /// Where it was asked to be, from the project on.
        named: Option<String>,
    },
    /// Nothing was made and nothing was paid.
    Refused(PictureRefusal),
    Cancelled,
}

/// Why nothing was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureRefusal {
    /// The plan of the account is used up.
    Allowance,
    /// The wallet has too little.
    Wallet,
    Suspended,
    /// Too many at once.
    Rate,
    /// It was described at too great length.
    TooLong,
    /// The cloud was not reached.
    Network,
    Other,
}

impl PictureRefusal {
    /// What the `code` of a failure says.
    pub fn of_code(code: &str) -> Self {
        match code {
            "account_allowance_exhausted" => Self::Allowance,
            "account_wallet_insufficient" => Self::Wallet,
            "account_suspended" => Self::Suspended,
            "account_admission_rate_exceeded" | "rate-limited" => Self::Rate,
            "pipeline_input_invalid" => Self::TooLong,
            "unreachable" | "not-received" | "no-cloud-endpoint" => Self::Network,
            _ => Self::Other,
        }
    }

    /// Whether money helps.
    pub const fn is_about_money(self) -> bool {
        matches!(self, Self::Allowance | Self::Wallet)
    }
}

/// Why a picture that was paid for is not on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotSaved {
    Network,
    /// What came is not what the cloud has.
    Incomplete,
    /// Whoever asked for it is not signed in any more.
    SignedOut,
    /// The cloud does not have it any more.
    Gone,
    /// There is no room for it here.
    Full,
    Other,
}

impl NotSaved {
    /// What the `code` of a failure says. That there is no room it does not tell apart.
    pub fn of_code(code: &str) -> Self {
        match code {
            "network" => Self::Network,
            "size-mismatch" | "sha256-mismatch" => Self::Incomplete,
            "not-authenticated" | "account-changed" => Self::SignedOut,
            "not-found" => Self::Gone,
            _ => Self::Other,
        }
    }
}
