//! What the settings page lists of the egress desk: the sites that are allowed for good, what was let through
//! for this run, and the destinations a tier let through without a question.

use codepuppy_permissions::egress_documents::{EgressLogRecord, read_passes};
use codepuppy_permissions::egress_held::summarize_passes;

pub(crate) use codepuppy_permissions::egress_held::{PassedDestination as Passes, RunGrant, egress_place as place};

use super::*;

/// Everything the page lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EgressListing {
    pub(crate) sites: Vec<EgressGrantRecord>,
    pub(crate) this_run: Vec<RunGrant>,
    pub(crate) passes: Vec<Passes>,
    /// What is kept of the sites or the passes could not be read, or the last change of it not be written.
    pub(crate) is_unsaved: bool,
}

/// Two are the same as long as [`EgressDesk::listing`] says the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListingMark {
    revision: u64,
    fences: Vec<ProxyFence>,
}

impl EgressDesk {
    /// What [`Self::listing`] would be read for now. From a frame too.
    pub(crate) fn listing_mark(&self) -> ListingMark {
        let state = lock(&self.state);
        let fences = state.servers.iter().map(|(proxy, _)| proxy.current_fence()).collect();
        ListingMark { revision: state.policy.revision(), fences }
    }

    /// What the page lists. It reads the documents, so not from a frame.
    pub(crate) fn listing(&self) -> EgressListing {
        // Whatever is written now is on the disk after this.
        let _writing = lock(&self.writing);
        let sites = self.read_sites();
        let log = match self.documents.read(PolicyDocument::EgressPasses) {
            Ok(RawReadOutcome::Missing) => Some(Vec::new()),
            Ok(RawReadOutcome::Bytes(bytes)) => read_passes(&bytes).ok(),
            Err(_) => None,
        };
        let state = lock(&self.state);
        let is_unsaved = sites.is_err() || log.is_none() || state.is_unsaved || !state.unwritten.is_empty();
        let unwritten = state.unwritten.iter().filter_map(EgressLogRecord::as_pass);
        let open = state.open_fences();
        EgressListing {
            sites: sites.map(|sites| sites.sites().to_vec()).unwrap_or_default(),
            this_run: state.policy.this_run_grants(&open),
            passes: summarize_passes(log.iter().flatten().chain(unwritten)),
            is_unsaved,
        }
    }

    /// Takes back what `lease` let through once. Its connections are closed, and the next one is asked about.
    /// Not from a frame.
    pub(crate) fn withdraw(&self, lease: LeaseId) {
        lock(&self.state).policy.withdraw_lease(lease);
        self.close_refused();
    }
}
