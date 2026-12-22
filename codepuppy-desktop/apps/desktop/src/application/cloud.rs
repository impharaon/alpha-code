//! Cloud use cases: first-party tool dispatch, read-only reconciliation and upload consent.

use super::*;

/// The pending runs as read, and what their read-only reconciliation found.
type RestoredCloud =
    (Result<codepuppy_cloud::CloudJobService, codepuppy_cloud::DomainError>, Option<codepuppy_cloud::RecoveryReport>);

impl CloudHost {
    /// The work that reads the pending runs and, with a transport, reconciles them read-only under
    /// `epoch`. Nothing is sent again.
    pub(super) fn restore(
        &self,
        ids: Arc<dyn IdMintPort>,
        clock: Arc<dyn ClockPort>,
        epoch: AccountEpoch,
    ) -> impl FnOnce() -> RestoredCloud + Send + use<> {
        let (storage, transport) = (Arc::clone(&self.storage), self.transport.clone());
        move || {
            let mut service = codepuppy_cloud::CloudJobService::load(storage.as_ref());
            let recovery = match (service.as_mut(), transport) {
                (Ok(service), Some(transport)) => {
                    let ctx = codepuppy_cloud::CloudContext {
                        transport: transport.as_ref(),
                        storage: storage.as_ref(),
                        ids: ids.as_ref(),
                        clock: clock.as_ref(),
                        account: &CurrentEpoch(epoch),
                    };
                    Some(service.recover_on_startup(&ctx))
                }
                _ => None,
            };
            (service, recovery)
        }
    }

    fn read(&self) -> Option<&codepuppy_cloud::CloudJobService> {
        self.service.as_ref().and_then(|service| service.as_ref().ok())
    }
}

/// The runs as they were read, or why they cannot be used.
fn readable(
    service: &mut Option<Result<codepuppy_cloud::CloudJobService, codepuppy_cloud::DomainError>>,
) -> Result<&mut codepuppy_cloud::CloudJobService, HostError> {
    let service = service.as_mut().ok_or(HostError::CloudOffline)?;
    service.as_mut().map_err(|error| HostError::Cloud(error.clone()))
}

impl HostCore {
    pub(super) fn cloud_frozen(&self) -> usize {
        self.cloud.read().map_or(0, |service| service.runs().iter().filter(|run| run.is_frozen()).count())
    }

    /// Freezes the runs of every account but the one of `epoch`. Sends nothing.
    pub(super) fn fence_cloud(&mut self, epoch: AccountEpoch) {
        if let Some(Ok(service)) = self.cloud.service.as_mut() {
            let ctx = codepuppy_cloud::CloudContext {
                transport: &NoCloud,
                storage: self.cloud.storage.as_ref(),
                ids: self.ids.as_ref(),
                clock: self.clock.as_ref(),
                account: &CurrentEpoch(epoch),
            };
            service.apply(codepuppy_cloud::Command::AccountChanged(epoch), &ctx).ok();
        }
    }
}

impl DesktopHost {
    /// Sends one first-party cloud tool call and waits for the answer, so never from a frame or a
    /// press handler. A billable call is ledgered before it leaves; an
    /// ambiguous answer is resolved read-only by request id, never by a second send.
    pub fn cloud_dispatch(
        &self,
        call: &codepuppy_cloud::CloudToolCall,
    ) -> Result<codepuppy_cloud::DispatchOutcome, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.finish_start();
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
        let outcome = readable(service)?.dispatch(call, &planner, &ctx)?;
        core.generation += 1;
        Ok(outcome)
    }

    /// Looks up an unconfirmed cloud run by its request id; nothing is sent again.
    pub fn cloud_reconcile(&self, request: &RequestId) -> Result<codepuppy_cloud::DispatchOutcome, HostError> {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.finish_start();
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
        let outcome = readable(&mut cloud.service)?.reconcile(request, &ctx)?;
        core.generation += 1;
        Ok(outcome)
    }

    pub fn cloud_snapshot(&self) -> Option<codepuppy_cloud::Snapshot> {
        self.core.borrow().cloud.read().map(codepuppy_cloud::CloudJobService::snapshot)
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
