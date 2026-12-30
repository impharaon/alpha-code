//! What a connector that was asked whether it works answered (writer `mcp-governance`). What that says of its package is
//! in [`crate::standing`]. Whoever runs the connector asks it: it is started, and the handshake is the one its use has.

use crate::connector_failure::ConnectorFailure;

/// A start failed because the connector's service wants the user to sign in.
pub const CONNECTOR_NEEDS_SIGN_IN: &str = "connector-needs-sign-in";
/// A start failed before the connector could show anything: what runs it cannot be asked, or does
/// not have it yet.
pub const CONNECTOR_OUT_OF_REACH: &str = "connector-out-of-reach";

/// What asking a connector came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// It started and answered.
    Healthy,
    /// It did not, with what it failed at where whoever runs it knows that.
    Failed(Option<ConnectorFailure>),
    /// It is there and wants the user to sign in, or to sign in again.
    NeedsAuth,
    /// Nobody could tell: it is neither called healthy nor failed.
    Unknown,
}

impl Verdict {
    /// What a start that failed with `code` says of the connector.
    pub fn of_failed_start(code: &str) -> Self {
        match code {
            CONNECTOR_OUT_OF_REACH => Self::Unknown,
            CONNECTOR_NEEDS_SIGN_IN => Self::NeedsAuth,
            code => Self::Failed(ConnectorFailure::of_code(code)),
        }
    }

    /// What is said of connectors that were asked together. One that failed decides before one that waits, and
    /// one nobody could tell about keeps the others from being called healthy.
    pub fn of_all(verdicts: impl IntoIterator<Item = Self>) -> Self {
        let rank = |verdict: &Self| match verdict {
            Self::Failed(_) => 0,
            Self::NeedsAuth => 1,
            Self::Unknown => 2,
            Self::Healthy => 3,
        };
        verdicts.into_iter().min_by_key(rank).unwrap_or(Self::Unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_failed_says_what_is_missing_or_that_nobody_could_tell() {
        for (code, verdict) in [
            ("connector-out-of-reach", Verdict::Unknown),
            ("connector-needs-sign-in", Verdict::NeedsAuth),
            (ConnectorFailure::ProgramMissing.code(), Verdict::Failed(Some(ConnectorFailure::ProgramMissing))),
            ("something else", Verdict::Failed(None)),
        ] {
            assert_eq!(Verdict::of_failed_start(code), verdict, "{code}");
        }
    }

    #[test]
    fn several_connectors_are_only_called_healthy_when_each_of_them_answered() {
        let missing = Verdict::Failed(Some(ConnectorFailure::ProgramMissing));
        for (verdicts, all) in [
            (&[Verdict::Healthy, Verdict::Healthy][..], Verdict::Healthy),
            (&[Verdict::Healthy, Verdict::Unknown], Verdict::Unknown),
            (&[Verdict::Unknown, Verdict::NeedsAuth, Verdict::Healthy], Verdict::NeedsAuth),
            (&[Verdict::NeedsAuth, missing, Verdict::Failed(None)], missing),
            (&[], Verdict::Unknown),
        ] {
            assert_eq!(Verdict::of_all(verdicts.iter().copied()), all, "{verdicts:?}");
        }
    }
}
