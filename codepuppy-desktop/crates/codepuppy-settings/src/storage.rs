//! How much the application keeps on this computer, for the page of the settings that says so and lets the user free what
//! no extension needs any more (`StorageSection.tsx` of the released client). Whoever keeps the files counts them; what
//! the page goes by is a [`StorageReview`].

/// The contents of packages that lie here, and how many of them no package needs any more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeptContent {
    pub all: usize,
    pub unneeded: usize,
}

/// What something is kept for, in the order of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageKind {
    Chats,
    Extensions,
    Cache,
    Backups,
}

impl StorageKind {
    pub const ALL: [Self; 4] = [Self::Chats, Self::Extensions, Self::Cache, Self::Backups];
}

/// How many bytes are kept for each kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageUsage([u64; StorageKind::ALL.len()]);

impl StorageUsage {
    pub fn new(bytes: impl FnMut(StorageKind) -> u64) -> Self {
        Self(StorageKind::ALL.map(bytes))
    }

    pub fn kinds(self) -> impl Iterator<Item = (StorageKind, u64)> {
        StorageKind::ALL.into_iter().zip(self.0)
    }
}

/// What is done about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageStep {
    /// Looks how it is now.
    Check,
    /// Removes what no package needs any more, and looks again.
    Free,
}

/// What a step came to for the contents of the packages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageFound {
    Counted {
        content: KeptContent,
        /// How many the step removed, when it was to.
        freed: Option<usize>,
    },
    /// A package is being installed or updated: nobody can say yet what it needs.
    Changing,
    /// The list of the packages cannot be read, so nothing was removed.
    Unreadable,
    /// The step did not come back.
    Unfinished,
}

/// What the page goes by: how it was at the last look, and the step under way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageReview {
    usage: Option<StorageUsage>,
    found: Option<StorageFound>,
    step: Option<StorageStep>,
}

impl StorageReview {
    /// `step` is on its way.
    pub const fn begins(&mut self, step: StorageStep) {
        self.step = Some(step);
    }

    /// It came back with how much there is now.
    pub const fn ends(&mut self, usage: StorageUsage, found: StorageFound) {
        *self = Self { usage: Some(usage), found: Some(found), step: None };
    }

    /// It never came back. How much there was still stands.
    pub const fn breaks_off(&mut self) {
        (self.found, self.step) = (Some(StorageFound::Unfinished), None);
    }

    /// How much there was at the last look; `None` before there was one.
    pub const fn usage(&self) -> Option<StorageUsage> {
        self.usage
    }

    pub const fn found(&self) -> Option<StorageFound> {
        self.found
    }

    /// The step under way.
    pub const fn step(&self) -> Option<StorageStep> {
        self.step
    }

    /// Whether there is something to free.
    pub const fn can_free(&self) -> bool {
        matches!(self.found, Some(StorageFound::Counted { content, .. }) if content.unneeded > 0)
    }

    /// Whether `step` can be done now: there is one at a time, and only what is there can be freed.
    pub const fn takes(&self, step: StorageStep) -> bool {
        self.step.is_none() && (matches!(step, StorageStep::Check) || self.can_free())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_page_goes_by_the_last_look_while_another_one_is_under_way_or_broke_off() {
        let takes = |review: &StorageReview| [StorageStep::Check, StorageStep::Free].map(|step| review.takes(step));
        let mut review = StorageReview::default();
        assert_eq!((review.usage(), review.found(), review.step(), review.can_free()), (None, None, None, false));
        assert_eq!(takes(&review), [true, false], "nobody knows yet of anything to free");
        review.begins(StorageStep::Check);
        assert_eq!((review.step(), takes(&review)), (Some(StorageStep::Check), [false, false]));
        let counted = |unneeded, freed| StorageFound::Counted { content: KeptContent { all: 5, unneeded }, freed };
        let (more, less) = (StorageUsage([1, 2, 3, 4]), StorageUsage([1, 1, 3, 4]));
        review.ends(more, counted(2, None));
        assert_eq!((review.usage(), review.step(), review.can_free()), (Some(more), None, true));
        assert_eq!(takes(&review), [true, true]);
        review.begins(StorageStep::Free);
        assert_eq!((review.usage(), review.step()), (Some(more), Some(StorageStep::Free)));
        assert_eq!(takes(&review), [false, false], "a second press does nothing");
        review.ends(less, counted(0, Some(2)));
        assert_eq!((review.usage(), review.found()), (Some(less), Some(counted(0, Some(2)))));
        assert_eq!(takes(&review), [true, false], "there is nothing left to free");
        for found in [StorageFound::Changing, StorageFound::Unreadable] {
            review.ends(more, found);
            assert_eq!(takes(&review), [true, false], "{found:?}");
        }
        review.begins(StorageStep::Check);
        review.breaks_off();
        assert_eq!((review.usage(), review.found(), review.step()), (Some(more), Some(StorageFound::Unfinished), None));
    }
}
