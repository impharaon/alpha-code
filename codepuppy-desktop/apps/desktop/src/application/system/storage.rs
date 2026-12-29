//! 本机存储 of the settings: a lane looks how much the application keeps on this computer, and removes what no extension
//! needs any more when the user says so.

use std::sync::PoisonError;

use codepuppy_settings::storage::{StorageReview, StorageStep};
use codepuppy_storage::usage::StoragePlaces;

use super::*;

/// What the host keeps of it.
pub(in crate::application) struct Storage {
    /// `None` where nobody knows the folders.
    places: Option<StoragePlaces>,
    review: StorageReview,
}

impl Storage {
    pub(super) fn new(places: Option<StoragePlaces>) -> Self {
        Self { places, review: StorageReview::default() }
    }

    /// As the page says it; `None` where nobody knows the folders.
    pub(in crate::application) fn review(&self) -> Option<StorageReview> {
        self.places.as_ref().map(|_| self.review)
    }
}

impl HostCore {
    /// Has a lane do `step` where it can be done now.
    pub(in crate::application) fn review_storage(&mut self, step: StorageStep) -> Result<(), HostError> {
        let storage = &self.system.storage;
        let Some(places) = storage.places.clone().filter(|_| storage.review.takes(step)) else { return Ok(()) };
        let (packages, writes) = (Arc::clone(self.extensions.shared()), Arc::clone(&self.kernel.writes));
        let look = move || -> Settle<SystemScope> {
            // No clear empties the data root meanwhile.
            let _reading = writes.enter(|_| {});
            let found = packages.lock().unwrap_or_else(PoisonError::into_inner).review_content(step);
            let usage = places.measure();
            Box::new(move |own, _, _| {
                own.storage.review.ends(usage, found);
                None
            })
        };
        let look = Job::on(LaneName::Files, look).within(&[]).lost_untold();
        self.submit(look.if_lost(|own, _, _| own.storage.review.breaks_off()))?;
        self.system.storage.review.begins(step);
        self.kernel.redraw();
        Ok(())
    }
}
