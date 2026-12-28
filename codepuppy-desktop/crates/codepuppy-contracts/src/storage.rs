//! Storage port data shared by domains and the storage adapter (design §4.7, R4).

use serde::{Deserialize, Serialize};

/// Result of a side-effect-free read: the file is absent, or these are its exact bytes.
/// A read never renames, repairs, creates or truncates anything.
#[derive(Clone, PartialEq, Eq)]
pub enum RawReadOutcome {
    Missing,
    Bytes(Vec<u8>),
}

impl std::fmt::Debug for RawReadOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str("Missing"),
            Self::Bytes(bytes) => write!(f, "Bytes({} bytes)", bytes.len()),
        }
    }
}

/// The places of a document that is always written whole in which something lies that could not be read. The first
/// place is the file it has. What could not be read is never written over: what is known goes to a later place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unread(u32);

impl Unread {
    /// Every place there is: nothing was looked at yet.
    pub const ALL: Self = Self(u32::MAX);

    pub const fn is_none(self) -> bool {
        self.0 == 0
    }

    pub const fn has(self, place: u32) -> bool {
        self.0 & 1 << place != 0
    }

    /// The same with `place`, which is one of [`Self::ALL`].
    pub const fn with(self, place: u32) -> Self {
        Self(self.0 | 1 << place)
    }

    pub fn places(self) -> impl DoubleEndedIterator<Item = u32> {
        (0..u32::BITS).filter(move |place| self.has(*place))
    }
}

/// Whether a durable write must be readable by the current user only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Confidentiality {
    Ordinary,
    OwnerOnly,
}

/// Closed classification of storage failures; no paths or contents are carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "kebab-case")]
pub enum StorageFailure {
    #[error("permission denied")]
    PermissionDenied,
    #[error("the target is not a regular file")]
    NotAFile,
    #[error("the target lies outside the data root")]
    OutsideDataRoot,
    #[error("no space left on the device")]
    StorageFull,
    #[error("the operation was interrupted")]
    Interrupted,
    /// What is stored is no document of this build. It is left as it is and never written over.
    #[error("the stored document cannot be used")]
    Unreadable,
    /// The operating system's key store did not seal what may not be stored in the clear.
    #[error("no key store is available")]
    KeyStoreUnavailable,
    #[error("the storage operation failed")]
    Other,
}

/// What becomes of a value that was `read`, is `typed` now and was `stored` by somebody else meanwhile: whatever one
/// of the two made of it. `None` when both changed it, each in its own way: that is for the user to look at.
pub fn joined<T: PartialEq>(read: T, typed: T, stored: T) -> Option<T> {
    if typed == stored || stored == read {
        Some(typed)
    } else if typed == read {
        Some(stored)
    } else {
        None
    }
}
