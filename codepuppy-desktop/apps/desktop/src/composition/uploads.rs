//! The files the host uploads, where the cloud transport finds them by their digest.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_platform::UploadSourcePort;

/// The files of the upload that runs now. The cloud lane sends one request at a time, so a file is
/// here only while its own request needs it.
#[derive(Default)]
pub struct UploadShelf(Mutex<BTreeMap<Sha256Digest, Arc<[u8]>>>);

impl UploadShelf {
    /// Offers `files` to the transport until the returned hold is dropped.
    pub fn hold(self: Arc<Self>, files: impl IntoIterator<Item = Arc<[u8]>>) -> HeldUploads {
        let files: BTreeMap<_, _> = files.into_iter().map(|bytes| (Sha256Digest::hash_bytes(&bytes), bytes)).collect();
        let digests = files.keys().copied().collect();
        self.0.lock().unwrap_or_else(PoisonError::into_inner).extend(files);
        HeldUploads { shelf: self, digests }
    }
}

impl UploadSourcePort for UploadShelf {
    fn file(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(digest).cloned()
    }
}

/// Files on the shelf; dropping it takes them away.
pub struct HeldUploads {
    shelf: Arc<UploadShelf>,
    digests: Vec<Sha256Digest>,
}

impl Drop for HeldUploads {
    fn drop(&mut self) {
        let mut files = self.shelf.0.lock().unwrap_or_else(PoisonError::into_inner);
        for digest in &self.digests {
            files.remove(digest);
        }
    }
}
