//! Storage port data shared by domains and the storage adapter (design §4.7, R4).

use std::collections::BTreeSet;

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

/// Which files of a document could not be read. One that is always written whole may lie in several, each with a number,
/// and one with a higher number was written later. What could not be read is never written over: what is known goes to a
/// later one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unread(BTreeSet<u32>);

impl Unread {
    pub fn is_none(&self) -> bool {
        self.0.is_empty()
    }

    pub fn has(&self, number: u32) -> bool {
        self.0.contains(&number)
    }

    /// The same with the file `number`.
    #[must_use]
    pub fn with(mut self, number: u32) -> Self {
        self.0.insert(number);
        self
    }

    /// Their numbers, the lowest first.
    pub fn numbers(&self) -> impl DoubleEndedIterator<Item = u32> {
        self.0.iter().copied()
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
