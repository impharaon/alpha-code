//! Where a release is installed by its own installer: the released client offers its download there.

use std::path::Path;

use codepuppy_contracts::entities::ReleaseChannel;

use super::{FailedInstallation, UpdateFailure};
use crate::release_manifest::ReleaseVersion;

/// There is none.
pub(super) enum InstalledApp {}

impl InstalledApp {
    pub(super) fn of(_: &Path, _: &Path, _: ReleaseChannel) -> Option<Self> {
        None
    }

    pub(super) fn version(&self) -> &ReleaseVersion {
        match *self {}
    }

    pub(super) fn is_replaceable(&self) -> bool {
        match *self {}
    }

    pub(super) fn lay_out(&self, _: &ReleaseVersion, _: &str, _: &Path) -> Result<(), UpdateFailure> {
        match *self {}
    }

    pub(super) fn laid_out(&self) -> Option<ReleaseVersion> {
        match *self {}
    }

    pub(super) fn hand_over(&self) -> Result<(), UpdateFailure> {
        match *self {}
    }

    pub(super) fn take_failure(&self) -> Option<FailedInstallation> {
        match *self {}
    }
}

pub(super) fn run_helper() {}
