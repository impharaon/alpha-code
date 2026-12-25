//! What a connector that was asked whether it works answered, and what that says of the package it is of (writer
//! `mcp-governance`). Whoever runs the connector asks it: it is started, and the handshake is the one its use has.

use crate::connector_failure::ConnectorFailure;
use crate::governance::ConnectorHealth;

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

    pub const fn health(self) -> Option<ConnectorHealth> {
        match self {
            Self::Healthy => Some(ConnectorHealth::Connected),
            Self::Failed(_) => Some(ConnectorHealth::Failed),
            Self::NeedsAuth => Some(ConnectorHealth::NeedsAuth),
            Self::Unknown => None,
        }
    }
}

/// How a package is whose connectors are as `healths` say, those nobody asked left out: as the one the user has
/// to do something about, and then as the one that is worst off.
pub fn health_of_package(healths: impl IntoIterator<Item = ConnectorHealth>) -> Option<ConnectorHealth> {
    let order = [
        ConnectorHealth::NeedsAuth,
        ConnectorHealth::Failed,
        ConnectorHealth::Starting,
        ConnectorHealth::Dormant,
        ConnectorHealth::Connected,
    ];
    let rank = |health: &ConnectorHealth| order.iter().position(|other| other == health).unwrap_or(order.len());
    healths.into_iter().min_by_key(rank)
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

    #[test]
    fn a_package_asks_for_the_sign_in_one_of_its_connectors_wants() {
        let seen = [ConnectorHealth::Connected, ConnectorHealth::Failed, ConnectorHealth::NeedsAuth];
        assert_eq!(health_of_package(seen), Some(ConnectorHealth::NeedsAuth));
        assert_eq!(health_of_package(seen.into_iter().take(2)), Some(ConnectorHealth::Failed));
        assert_eq!(health_of_package([]), None, "nobody asked any of them");
    }
}
