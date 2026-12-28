//! What a connector that was asked whether it works answered (writer `mcp-governance`). What that says of its package is
//! in [`crate::standing`]. Whoever runs the connector asks it: it is started, and the handshake is the one its use has.

use crate::connector_failure::ConnectorFailure;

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
