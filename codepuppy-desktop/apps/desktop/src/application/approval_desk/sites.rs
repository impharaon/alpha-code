//! What the settings page lists of the egress desk: the sites that are allowed for good, what was let through
//! until the engine ends, and the destinations a tier let through without a question.

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_permissions::egress_cua::PassBasis;
use codepuppy_permissions::egress_documents::{EgressLogRecord, read_passes};

use super::*;

/// What the user let through once: every connection to this destination, as long as the engine and the account
/// are the ones it was allowed for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunGrant {
    pub(crate) lease: LeaseId,
    pub(crate) destination: EgressDestination,
    pub(crate) at: UtcTimestamp,
}

/// The connections to one destination that a tier let through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Passes {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) count: usize,
    pub(crate) first: SavedAt,
    pub(crate) last: SavedAt,
}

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

/// Names the destination as the card does.
pub(crate) fn place(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

impl EgressDesk {
    /// What [`Self::listing`] would be read for now. From a frame too.
    pub(crate) fn listing_mark(&self) -> ListingMark {
        let state = lock(&self.state);
        let fences = state.served.iter().map(|served| served.proxy.current_fence()).collect();
        ListingMark { revision: state.revision, fences }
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
        let mut passes: BTreeMap<(String, u16), Passes> = BTreeMap::new();
        let unwritten = state.unwritten.iter().filter_map(EgressLogRecord::as_pass);
        for record in log.iter().flatten().chain(unwritten) {
            let (host, port, at) = (record.host().to_owned(), record.port(), record.at());
            let new = || Passes { host: host.clone(), port, count: 0, first: at.clone(), last: at.clone() };
            let known = passes.entry((host.clone(), port)).or_insert_with(new);
            known.count += 1;
            known.first = known.first.clone().min(at.clone());
            known.last = known.last.clone().max(at.clone());
        }
        let current = |served: &'_ ServedProxy| {
            served.policy.fence().account_epoch == served.proxy.current_fence().account_epoch
        };
        let granted = state.served.iter().filter(|served| current(served)).flat_map(|served| served.policy.passes());
        let granted = granted.filter(|pass| matches!(pass.basis, PassBasis::Approval { .. }));
        EgressListing {
            sites: sites.map(|sites| sites.sites().to_vec()).unwrap_or_default(),
            this_run: granted
                .map(|pass| RunGrant { lease: pass.lease, destination: pass.destination.clone(), at: pass.issued_at })
                .collect(),
            passes: passes.into_values().collect(),
            is_unsaved,
        }
    }

    /// Takes back what `lease` let through once. Its connections are closed, and the next one is asked about.
    /// Not from a frame.
    pub(crate) fn withdraw(&self, lease: LeaseId) {
        {
            let mut state = lock(&self.state);
            for served in &mut state.served {
                served.policy.release(lease);
            }
            state.revision += 1;
        }
        self.close_refused();
    }
}
