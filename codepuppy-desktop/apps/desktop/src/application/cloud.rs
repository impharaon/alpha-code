//! Cloud use cases: first-party tool dispatch, read-only reconciliation and upload consent.

use super::*;

impl HostCore {
    pub(super) fn cloud_frozen(&self) -> usize {
        self.cloud.service.as_ref().map_or(0, |service| service.runs().iter().filter(|run| run.is_frozen()).count())
    }
}

impl DesktopHost {
    /// Sends one first-party cloud tool call. A billable call is ledgered before it leaves; an
    /// ambiguous answer is resolved read-only by request id, never by a second send.
    pub fn cloud_dispatch(
        &self,
        call: &codepuppy_cloud::CloudToolCall,
    ) -> Result<codepuppy_cloud::DispatchOutcome, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let transport = core.cloud.transport.clone().ok_or(HostError::CloudOffline)?;
        let limits = core.cloud.limits.map_err(|_| HostError::CloudOffline)?;
        let epoch = CurrentEpoch(core.account.published_epoch);
        let CloudHost { service, storage, consents, .. } = &mut core.cloud;
        let planner = codepuppy_cloud::CloudRequestPlanner::new(&limits, consents);
        let ctx = codepuppy_cloud::CloudContext {
            transport: transport.as_ref(),
            storage: storage.as_ref(),
            ids: core.ids.as_ref(),
            clock: core.clock.as_ref(),
            account: &epoch,
        };
        let service = service.as_mut().map_err(|error| HostError::Cloud(error.clone()))?;
        let outcome = service.dispatch(call, &planner, &ctx)?;
        core.generation += 1;
        Ok(outcome)
    }

    /// Looks up an unconfirmed cloud run by its request id; nothing is sent again.
    pub fn cloud_reconcile(&self, request: &RequestId) -> Result<codepuppy_cloud::DispatchOutcome, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        let transport = core.cloud.transport.clone().ok_or(HostError::CloudOffline)?;
        let epoch = CurrentEpoch(core.account.published_epoch);
        let cloud = &mut core.cloud;
        let ctx = codepuppy_cloud::CloudContext {
            transport: transport.as_ref(),
            storage: cloud.storage.as_ref(),
            ids: core.ids.as_ref(),
            clock: core.clock.as_ref(),
            account: &epoch,
        };
        let service = cloud.service.as_mut().map_err(|error| HostError::Cloud(error.clone()))?;
        let outcome = service.reconcile(request, &ctx)?;
        core.generation += 1;
        Ok(outcome)
    }

    pub fn cloud_snapshot(&self) -> Option<codepuppy_cloud::Snapshot> {
        self.core.borrow().cloud.service.as_ref().ok().map(codepuppy_cloud::CloudJobService::snapshot)
    }

    /// What the start's read-only reconciliation of unfinished cloud runs found.
    pub fn cloud_recovery(&self) -> Option<codepuppy_cloud::RecoveryReport> {
        self.core.borrow().cloud.recovery.clone()
    }

    /// The user agreed to upload the attachment with this digest to the cloud under the current
    /// account. A dispatch carrying it is refused until this is recorded; another account's
    /// consent does not count.
    pub fn grant_upload_consent(&self, digest: codepuppy_contracts::primitives::Sha256Digest) {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        let epoch = core.account.published_epoch;
        core.cloud.consents.grant(epoch, digest);
    }
}
